import SwiftUI

/// 某个终端 / Agent 对话的「定时任务」：列表 + 新建 / 编辑 / 暂停 / 立即运行 / 删除。
struct TabSchedulesSheet: View {
    let target: TabScheduleTarget
    let model: TabSchedulesModel
    let canWrite: Bool
    @State private var path: [Page] = []
    @State private var deleting: TabSchedule?
    @State private var problem: String?
    @State private var busy: Set<String> = []
    @Environment(\.dismiss) private var dismiss

    enum Page: Hashable {
        case create
        case edit(String)
        case runs(String)
    }

    private var items: [TabSchedule] { model.schedules(for: target) }

    var body: some View {
        NavigationStack(path: $path) {
            list
                .navigationTitle("定时任务")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { Button("完成") { dismiss() } }
                    if canWrite {
                        ToolbarItem(placement: .primaryAction) {
                            Button("新建定时任务", systemImage: "plus") { path.append(.create) }
                                .accessibilityIdentifier("tabSchedule.create")
                        }
                    }
                }
                .navigationDestination(for: Page.self) { page(for: $0) }
                .confirmationDialog("删除这条定时任务？", isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
                                    titleVisibility: .visible, presenting: deleting) { schedule in
                    Button("删除", role: .destructive) { act(schedule) { try await model.delete(schedule.id) } }
                } message: { schedule in
                    Text("\(schedule.summaryText)：\(TabScheduleText.clip(schedule.title))")
                }
                .alert("没能完成", isPresented: Binding(get: { problem != nil }, set: { if !$0 { problem = nil } })) {
                    Button("好") {}
                } message: {
                    Text(problem ?? "")
                }
        }
        .presentationDetents([.medium, .large])
        // 打开期间跟得紧一点：「立即运行」的结果十来秒内能看到
        .task {
            while !Task.isCancelled {
                await model.reload()
                try? await Task.sleep(for: .seconds(5))
            }
        }
        #if DEBUG
        // 调试：`-tabScheduleEdit YES` 打开定时任务 sheet 后直接进新建表单（截图用）
        .onAppear { if UserDefaults.standard.bool(forKey: "tabScheduleEdit") { path = [.create] } }
        #endif
    }

    @ViewBuilder private func page(for page: Page) -> some View {
        switch page {
        case .create:
            TabScheduleEditorView(target: target, schedule: nil, model: model) { path = [] }
        case .edit(let id):
            if let schedule = model.schedules.first(where: { $0.id == id }) {
                TabScheduleEditorView(target: target, schedule: schedule, model: model) { path = [] }
            } else {
                gone
            }
        case .runs(let id):
            TabScheduleRunsView(id: id, model: model)
        }
    }

    private var gone: some View { ContentUnavailableView("这条定时任务已经不在了", systemImage: "clock.badge.xmark") }

    private var list: some View {
        List {
            Section {
                ForEach(items) { row($0) }
            } header: {
                if !items.isEmpty { Text(target.title).textCase(nil).lineLimit(1) }
            } footer: {
                if !items.isEmpty { Text(footer) }
            }
        }
        .overlay {
            if items.isEmpty {
                ContentUnavailableView {
                    Label("还没有定时任务", systemImage: "clock")
                } description: {
                    Text(emptyText)
                } actions: {
                    if canWrite {
                        Button("新建定时任务") { path.append(.create) }.buttonStyle(.borderedProminent)
                    }
                }
            }
        }
        .accessibilityIdentifier("tabSchedule.list")
    }

    private var emptyText: String {
        if let error = model.loadError { return error }
        let what = target.isShell ? "到点自动在「\(target.title)」里执行一条命令。" : "到点自动给「\(target.title)」发一句话。"
        return canWrite ? what : what + "\n电脑开启了远程只读，\(BuildTarget.deviceNoun)上只能查看。"
    }

    private var footer: String {
        var parts = ["规则按电脑的本地时间，下次运行换算成\(BuildTarget.deviceNoun)上的时间。CC-Panes 在电脑上开着才会执行。"]
        if !canWrite { parts.append("电脑开启了远程只读，\(BuildTarget.deviceNoun)上只能查看。") }
        if let error = model.loadError { parts.append("没能刷新：\(error)") }
        return parts.joined(separator: "\n")
    }

    private func row(_ schedule: TabSchedule) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Button { if editable(schedule) { path.append(.edit(schedule.id)) } } label: {
                TabScheduleRow(schedule: schedule)
            }
            .buttonStyle(.plain)
            if busy.contains(schedule.id) {
                ProgressView().frame(width: 32, height: 32)
            } else {
                Menu { actions(schedule) } label: {
                    Image(systemName: "ellipsis").foregroundStyle(.secondary).frame(width: 32, height: 32)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("更多操作")
            }
        }
        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
            if canWrite {
                Button("删除", systemImage: "trash") { deleting = schedule }.tint(.red)
                Button(schedule.enabled ? "暂停" : "恢复", systemImage: schedule.enabled ? "pause" : "play") { toggle(schedule) }
                    .tint(.orange)
            }
        }
        .contextMenu { actions(schedule) }
    }

    private func editable(_ schedule: TabSchedule) -> Bool { canWrite && schedule.rule.isEditable }

    @ViewBuilder private func actions(_ schedule: TabSchedule) -> some View {
        if canWrite {
            Button("立即运行", systemImage: "play.circle") { act(schedule) { try await model.runNow(schedule.id) } }
                .disabled(schedule.closedAt != nil || schedule.runRequestedAt != nil)
            Button(schedule.enabled ? "暂停" : "恢复", systemImage: schedule.enabled ? "pause.circle" : "play") { toggle(schedule) }
            Button("编辑", systemImage: "pencil") { path.append(.edit(schedule.id)) }
                .disabled(!schedule.rule.isEditable)
        }
        Button("运行记录", systemImage: "list.bullet.rectangle") { path.append(.runs(schedule.id)) }
        if canWrite {
            Button("删除", systemImage: "trash", role: .destructive) { deleting = schedule }
        }
    }

    private func toggle(_ schedule: TabSchedule) {
        act(schedule) { try await model.setEnabled(schedule.id, !schedule.enabled) }
    }

    private func act(_ schedule: TabSchedule, _ body: @escaping () async throws -> Void) {
        guard busy.insert(schedule.id).inserted else { return }
        Task {
            defer { busy.remove(schedule.id) }
            do { try await body() } catch { problem = error.localizedDescription }
        }
    }
}

/// 一条定时：要发的话 / 规则 / 下次时间或停着的原因 / 上次结果。
private struct TabScheduleRow: View {
    let schedule: TabSchedule

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(schedule.title).font(.body.weight(.medium)).lineLimit(2)
            Text(schedule.summaryText).font(.subheadline).foregroundStyle(.secondary)
            Text(TabScheduleText.state(schedule)).font(.footnote.weight(.medium))
                .foregroundStyle(schedule.closedAt != nil ? Color.orange : schedule.active ? Color.accentColor : Color.secondary)
            if schedule.closedAt != nil {
                Text("在电脑上重新打开这个标签会自动恢复").font(.footnote).foregroundStyle(.secondary)
            }
            if let last = TabScheduleText.lastResult(schedule) {
                Text(last).font(.footnote).lineLimit(2)
                    .foregroundStyle(schedule.recentRuns.first?.failed == true ? Color.red : Color.secondary)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .opacity(schedule.active || schedule.runRequestedAt != nil ? 1 : 0.7)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

/// 运行记录（最多 50 条）。
private struct TabScheduleRunsView: View {
    let id: String
    let model: TabSchedulesModel
    @State private var runs: [TabScheduleRun]?
    @State private var error: String?

    var body: some View {
        List(runs ?? []) { run in
            VStack(alignment: .leading, spacing: 2) {
                HStack {
                    Text(run.statusLabel).foregroundStyle(run.failed ? Color.red : Color.primary)
                    Spacer(minLength: 8)
                    Text([run.triggerLabel, run.date.map { TabScheduleText.time($0) }].compactMap { $0 }.joined(separator: " · "))
                        .font(.footnote).foregroundStyle(.secondary)
                }
                if let detail = nonEmpty(run.detail) {
                    Text(detail).font(.footnote).foregroundStyle(.secondary)
                }
            }
            .accessibilityElement(children: .combine)
        }
        .overlay {
            if let error {
                ContentUnavailableView("没能加载运行记录", systemImage: "exclamationmark.triangle", description: Text(error))
            } else if runs == nil {
                ProgressView()
            } else if runs?.isEmpty == true {
                ContentUnavailableView("还没有运行过", systemImage: "clock")
            }
        }
        .navigationTitle("运行记录")
        .navigationBarTitleDisplayMode(.inline)
        .task { await load() }
        .refreshable { await load() }
    }

    private func load() async {
        do {
            runs = try await model.runs(id)
            error = nil
        } catch {
            if runs == nil { self.error = error.localizedDescription }
        }
    }
}

// MARK: - 入口共用件

extension View {
    /// 弹出某个会话的定时任务。
    func tabSchedulesSheet(_ target: Binding<TabScheduleTarget?>, hub: ConnectionHub?) -> some View {
        sheet(item: target) { value in
            if let link = hub?.link(value.computerId), let model = link.tabSchedules {
                TabSchedulesSheet(target: value, model: model, canWrite: link.canWrite)
            } else {
                ContentUnavailableView("电脑不在线", systemImage: "wifi.slash")
            }
        }
    }
}

/// 会话菜单里的「定时任务」；`action` 为 nil（旧版电脑端 / 没有标签）时不出现。
struct TabScheduleMenuItem: View {
    var count = 0
    let action: (() -> Void)?

    var body: some View {
        if let action {
            Button(count > 0 ? "定时任务（\(count)）" : "定时任务…", systemImage: "clock.arrow.2.circlepath", action: action)
        }
    }
}

/// 会话行的小钟：这个会话有还会触发的定时。
struct TabScheduleMark: View {
    let count: Int

    var body: some View {
        if count > 0 {
            Image(systemName: "clock.arrow.2.circlepath")
                .font(.caption2)
                .foregroundStyle(.secondary)
                .accessibilityLabel("\(count) 条定时任务")
        }
    }
}
