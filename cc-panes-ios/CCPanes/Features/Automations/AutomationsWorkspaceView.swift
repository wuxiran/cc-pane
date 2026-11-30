import SwiftUI

/// 定时任务主界面（桌面 `AutomationsDialog` + `AutomationsWorkspace.tsx`）：左栏任务列表，右栏三态——
/// 没选中 = 模板库；选中 = 详情（Prompt + 运行历史）；新建 / 编辑 = 表单。
/// iPad 以大尺寸 sheet 呈现（对应桌面的独立弹窗），iPhone 用 `AutomationsPhoneView`（列表 → 详情）。
struct AutomationsWorkspaceView: View {
    let link: ComputerLink?
    let computerName: String
    @Environment(\.dismiss) private var dismiss
    @State private var model: AutomationsModel
    @State private var selectedId: String?
    @State private var draft: AutomationDraft?
    @State private var debugApplied = false

    init(link: ComputerLink?, computerName: String) {
        self.link = link
        self.computerName = computerName
        _model = State(initialValue: AutomationsModel(api: link?.api))
    }

    private var workspaces: [Workspace] { link?.workspaces?.workspaces ?? [] }
    private var selected: AutomationDef? { model.defs.first { $0.id == selectedId } }

    var body: some View {
        HStack(spacing: 0) {
            AutomationTaskList(model: model, computerName: computerName,
                               selectedId: draft == nil ? selectedId : nil,
                               onSelect: { id in draft = nil; selectedId = id },
                               onNew: { selectedId = nil; startNew(nil) })
                .frame(width: 300)
            Divider().ignoresSafeArea()
            NavigationStack { detailPane }
        }
        .task(id: link?.api.map(ObjectIdentifier.init)) {
            model.attach(link?.api)
            await model.reload()
            applyDebugArguments()
            // 桌面靠 automations-changed 事件刷新；远程端轮询（到点派发 / 电脑端改动都能看到）。
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(15))
                await model.reload()
                await model.loadRuns(selectedId)
            }
        }
        .task(id: selectedId) { await model.loadRuns(selectedId) }
        .automationAlerts(model)
    }

    @ViewBuilder private var detailPane: some View {
        if let binding = Binding($draft) {
            AutomationEditorView(draft: binding, engines: model.engines, workspaces: workspaces,
                                 saving: model.saving, onCancel: { draft = nil }, onSave: save)
        } else if let selected {
            AutomationDetailView(def: selected, engineLabel: model.engineLabel(selected.engineId),
                                 workspaceName: selected.workspaceName ?? inferAutomationWorkspace(workspaces, cwd: selected.cwd),
                                 runs: model.runs,
                                 onToggleEnabled: { enabled in Task { await model.setEnabled(selected, enabled) } },
                                 onRunNow: { Task { await model.runNow(selected.id) } },
                                 onEdit: { draft = AutomationDraft(selected, inferredWorkspace: inferAutomationWorkspace(workspaces, cwd: selected.cwd)) })
                .toolbar(.hidden, for: .navigationBar)
                .overlay(alignment: .topTrailing) { floatingClose }
        } else {
            AutomationTemplateGallery { template in startNew(template) }
                .overlay(alignment: .topTrailing) { floatingClose }
                .toolbar(.hidden, for: .navigationBar)
        }
    }

    private var floatingClose: some View {
        Button { dismiss() } label: {
            Image(systemName: "xmark").font(.system(size: 13, weight: .semibold))
                .foregroundStyle(.secondary)
                .frame(width: 30, height: 30)
                .background(Color(uiColor: .tertiarySystemFill), in: Circle())
        }
        .buttonStyle(.plain)
        .padding(.top, 14).padding(.trailing, 16)
        .accessibilityLabel("关闭")
        .keyboardShortcut(.cancelAction)
    }

    private func startNew(_ template: AutomationTemplate?) {
        let workspace = workspaces.first
        var next = AutomationDraft(engineId: model.defaultEngineId, workspaceName: workspace?.name ?? "",
                                   cwd: workspace?.projects.first?.path ?? "")
        if let template { next.apply(template) }
        selectedId = nil
        draft = next
    }

    private func save() {
        guard let current = draft else { return }
        Task {
            if let saved = await model.save(current) {
                draft = nil
                selectedId = saved.id
                await model.loadRuns(saved.id)
            }
        }
    }

    /// 截图 / UI 调试：`-automationSelect <名称>` 选中任务，`-automationEdit YES` 打开其编辑表单
    /// （没选中时 = 从第一个模板新建）。
    private func applyDebugArguments() {
        #if DEBUG
        // 等真正拉到列表（sheet 可能先于连接打开）再应用
        guard !debugApplied, !model.defs.isEmpty else { return }
        debugApplied = true
        let defaults = UserDefaults.standard
        if let name = defaults.string(forKey: "automationSelect") {
            selectedId = model.defs.first { $0.name == name }?.id ?? model.defs.first?.id
        }
        if defaults.bool(forKey: "automationEdit") {
            if let selected {
                draft = AutomationDraft(selected, inferredWorkspace: inferAutomationWorkspace(workspaces, cwd: selected.cwd))
            } else {
                startNew(AutomationTemplate.all.first)
            }
        }
        #endif
    }
}

/// 左栏（桌面 `AutomationTaskList.tsx`）：标题 + 搜索、「新建任务」、按已开启 / 已暂停分组的任务列表。
/// 比桌面多：行内启用开关、最近一次运行状态（iPad 没有悬停，常用操作放到行上）。
struct AutomationTaskList: View {
    let model: AutomationsModel
    let computerName: String
    let selectedId: String?
    let onSelect: (String) -> Void
    let onNew: () -> Void
    @State private var searching = false
    @State private var query = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 1) {
                    Text("定时任务").font(.title3.weight(.semibold))
                    Text(computerName).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer()
                Button {
                    searching.toggle()
                    query = ""
                } label: {
                    Image(systemName: searching ? "xmark" : "magnifyingglass").frame(width: 32, height: 32)
                }
                .buttonStyle(.borderless)
                .accessibilityLabel("搜索任务")
            }
            .padding(.horizontal, 16)
            .frame(height: 60)
            if searching {
                TextField("按名称或 Prompt 搜索", text: $query)
                    .textFieldStyle(.roundedBorder)
                    .padding(.horizontal, 12).padding(.bottom, 8)
            }
            Button(action: onNew) {
                Label("新建任务", systemImage: "plus").frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 10).frame(height: 38).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .hoverEffect(.highlight)
            .padding(.horizontal, 8)
            .accessibilityIdentifier("automation.new")
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) { content }
                    .padding(.horizontal, 8).padding(.top, 12).padding(.bottom, 16)
            }
            .refreshable { await model.reload() }
        }
        .background(Color(uiColor: .secondarySystemBackground).ignoresSafeArea())
    }

    @ViewBuilder private var content: some View {
        if let error = model.loadError, model.defs.isEmpty {
            Label(error, systemImage: "exclamationmark.triangle").font(.footnote).foregroundStyle(.secondary)
                .padding(.horizontal, 10)
        } else if !model.loaded {
            ProgressView().frame(maxWidth: .infinity).padding(.top, 20)
        } else if model.defs.isEmpty {
            Text("还没有任务。从右侧挑一个模板开始。").font(.footnote).foregroundStyle(.tertiary)
                .padding(.horizontal, 10)
        } else if groups.isEmpty {
            Text("没有匹配的任务").font(.footnote).foregroundStyle(.tertiary).padding(.horizontal, 10)
        } else {
            ForEach(groups, id: \.title) { group in
                Text(group.title).font(.caption).foregroundStyle(.tertiary)
                    .padding(.horizontal, 10).padding(.top, 8).padding(.bottom, 2)
                ForEach(group.items) { def in
                    AutomationRow(def: def, lastRun: model.lastRuns[def.id], active: def.id == selectedId,
                                  onToggle: { enabled in Task { await model.setEnabled(def, enabled) } })
                        .contentShape(Rectangle())
                        .onTapGesture { onSelect(def.id) }
                        .accessibilityAddTraits(.isButton)
                }
            }
        }
    }

    private var groups: [(title: String, items: [AutomationDef])] {
        let needle = query.trimmingCharacters(in: .whitespaces).lowercased()
        let filtered = needle.isEmpty ? model.defs
            : model.defs.filter { "\($0.name)\n\($0.prompt)".lowercased().contains(needle) }
        return [("已开启", filtered.filter(\.enabled)), ("已暂停", filtered.filter { !$0.enabled })]
            .filter { !$0.1.isEmpty }
    }
}

/// 列表行：名称 / 下次运行 · 日程 / 最近一次运行 + 启用开关。iPad 左栏与 iPhone 列表共用。
struct AutomationRow: View {
    let def: AutomationDef
    let lastRun: AutomationRun?
    var active = false
    let onToggle: (Bool) -> Void

    var body: some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 3) {
                Text(def.name.isEmpty ? "新建任务" : def.name)
                    .foregroundStyle(def.enabled ? .primary : .secondary).lineLimit(1)
                Text(scheduleLine).font(.caption).foregroundStyle(.tertiary).lineLimit(1)
                if let lastRun {
                    HStack(spacing: 4) {
                        Circle().fill(lastRun.tone.color).frame(width: 6, height: 6)
                        Text("上次运行 · \(lastRun.label)").font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                    }
                }
            }
            Spacer(minLength: 4)
            Toggle("启用", isOn: Binding(get: { def.enabled }, set: { onToggle($0) }))
                .labelsHidden()
                .controlSize(.mini)
                .accessibilityLabel("启用 \(def.name)")
        }
        .padding(.horizontal, 10).padding(.vertical, 8)
        .background(active ? Color.accentColor.opacity(0.14) : .clear, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .accessibilityIdentifier("automation.row." + def.name)
    }

    private var scheduleLine: String {
        let schedule = AutomationSchedule.describe(def.schedule)
        return def.enabled ? "\(AutomationSchedule.describeNextRun(def.nextRunAt)) · \(schedule)" : schedule
    }
}

extension View {
    /// 操作失败弹窗 + 「已开始运行」提示（iPad / iPhone 共用）。
    func automationAlerts(_ model: AutomationsModel) -> some View {
        modifier(AutomationAlerts(model: model))
    }
}

private struct AutomationAlerts: ViewModifier {
    @Bindable var model: AutomationsModel

    func body(content: Content) -> some View {
        content
            .alert("操作失败", isPresented: Binding { model.actionError != nil } set: { if !$0 { model.actionError = nil } }) {
                Button("好", role: .cancel) {}
            } message: { Text(model.actionError ?? "") }
            .overlay(alignment: .bottom) {
                if let notice = model.notice {
                    Text(notice).font(.subheadline.weight(.medium))
                        .padding(.horizontal, 16).padding(.vertical, 10)
                        .background(.regularMaterial, in: Capsule())
                        .padding(.bottom, 24)
                        .transition(.move(edge: .bottom).combined(with: .opacity))
                        .task {
                            try? await Task.sleep(for: .seconds(2))
                            withAnimation { model.notice = nil }
                        }
                }
            }
            .animation(.snappy, value: model.notice)
    }
}
