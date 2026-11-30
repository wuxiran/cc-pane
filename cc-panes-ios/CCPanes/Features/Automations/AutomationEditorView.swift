import SwiftUI

/// 编辑表单（桌面 `AutomationEditor.tsx`）：名称 → Prompt（大输入框）→ 日程 / 引擎 → 工作空间与目录 → 高级。
/// 目录：选了工作空间就从其项目里挑，也可「自定义目录…」手填电脑上的绝对路径（iPad 没有电脑的文件浏览）。
struct AutomationEditorView: View {
    @Binding var draft: AutomationDraft
    let engines: [AcpEngineInfo]
    let workspaces: [Workspace]
    let saving: Bool
    let onCancel: () -> Void
    let onSave: () -> Void
    @State private var customCwd = false

    private static let customTag = "__custom__"

    private var projects: [WorkspaceProject] {
        workspaces.first { $0.name == draft.workspaceName }?.projects ?? []
    }

    var body: some View {
        Form {
            Section("名称") {
                TextField("名称", text: $draft.name)
                    .accessibilityIdentifier("automation.editor.name")
            }
            Section("Prompt") {
                TextField("描述 Agent 每次运行要做什么，越具体越好。", text: $draft.prompt, axis: .vertical)
                    .lineLimit(6...14)
                    .accessibilityIdentifier("automation.editor.prompt")
            }
            scheduleSection
            Section("运行位置") {
                Picker("所属工作空间", selection: workspaceBinding) {
                    Text("不归属工作空间（手填目录）").tag("")
                    ForEach(workspaces) { workspace in
                        Text(workspace.alias ?? workspace.name).tag(workspace.name)
                    }
                }
                if !draft.workspaceName.isEmpty, !projects.isEmpty, !customCwd {
                    Picker("工作目录", selection: cwdBinding) {
                        ForEach(projects) { project in
                            Text(project.alias ?? pathBasename(project.path)).tag(project.path)
                        }
                        Text("自定义目录…").tag(Self.customTag)
                    }
                    Text(draft.cwd).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                } else {
                    TextField("工作目录（电脑上的绝对路径）", text: $draft.cwd)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .font(.body.monospaced())
                }
            }
            Section {
                Stepper("超时：\(draft.timeoutMinutes) 分钟", value: $draft.timeoutMinutes, in: 1...720)
                Stepper("错过宽限：\(draft.graceMinutes) 分钟", value: $draft.graceMinutes, in: 0...1440)
                Toggle(isOn: $draft.autoApprove) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("自动放行权限请求（无人值守）")
                        Text("无头运行无法人工回答权限弹窗。开启后自动选择第一个允许选项。")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
            } header: {
                Text("高级")
            } footer: {
                Text("到点时电脑休眠 / 未运行，超过宽限才醒来的那一次记为「已错过」。")
            }
        }
        .accessibilityIdentifier("automation.editor")
        .navigationTitle(draft.id.isEmpty ? "新建任务" : "编辑任务")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) { Button("取消", action: onCancel) }
            ToolbarItem(placement: .confirmationAction) {
                if saving { ProgressView() } else {
                    Button("保存", action: onSave).disabled(!draft.canSave)
                        .accessibilityIdentifier("automation.editor.save")
                }
            }
        }
        .onAppear {
            customCwd = !draft.cwd.isEmpty && !projects.isEmpty && !projects.contains { $0.path == draft.cwd }
        }
    }

    private var scheduleSection: some View {
        Section("日程") {
            Picker("日程", selection: $draft.schedule.preset) {
                ForEach(AutomationSchedule.Preset.allCases) { preset in Text(preset.label).tag(preset) }
            }
            if draft.schedule.preset == .weekly {
                Picker("星期", selection: $draft.schedule.weekday) {
                    ForEach(0..<7, id: \.self) { day in Text(AutomationSchedule.weekdayLabels[day]).tag(day) }
                }
            }
            if draft.schedule.preset != .hourly && draft.schedule.preset != .custom {
                DatePicker("时间", selection: timeBinding, displayedComponents: .hourAndMinute)
            }
            if draft.schedule.preset == .custom {
                TextField("Cron 表达式（分 时 日 月 周）", text: $draft.schedule.cron)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .font(.body.monospaced())
            }
            Picker("Agent 引擎", selection: $draft.engineId) {
                if engines.isEmpty { Text(draft.engineId.isEmpty ? "—" : draft.engineId).tag(draft.engineId) }
                ForEach(engines) { engine in
                    Text(engine.available ? engine.label : "\(engine.label)（未安装）").tag(engine.id)
                        .selectionDisabled(!engine.available)
                }
            }
        }
    }

    private var workspaceBinding: Binding<String> {
        Binding(get: { draft.workspaceName }, set: { next in
            draft.workspaceName = next
            if let first = workspaces.first(where: { $0.name == next })?.projects.first {
                draft.cwd = first.path
                customCwd = false
            }
        })
    }

    private var cwdBinding: Binding<String> {
        Binding(get: { projects.contains { $0.path == draft.cwd } ? draft.cwd : Self.customTag }, set: { next in
            if next == Self.customTag {
                customCwd = true
            } else {
                draft.cwd = next
            }
        })
    }

    private var timeBinding: Binding<Date> {
        Binding(get: {
            let parts = draft.schedule.time.split(separator: ":").compactMap { Int($0) }
            var components = DateComponents()
            components.hour = parts.first ?? 9
            components.minute = parts.count > 1 ? parts[1] : 0
            return Calendar.current.date(from: components) ?? Date()
        }, set: { date in
            let components = Calendar.current.dateComponents([.hour, .minute], from: date)
            draft.schedule.time = String(format: "%02d:%02d", components.hour ?? 9, components.minute ?? 0)
        })
    }
}

/// 右栏空态（桌面 `AutomationTemplateGallery.tsx`）：「安排任务」标题 + 两列模板卡片。
struct AutomationTemplateGallery: View {
    let onPick: (AutomationTemplate) -> Void
    @Environment(\.horizontalSizeClass) private var sizeClass

    var body: some View {
        ScrollView {
            VStack(spacing: 0) {
                Image(systemName: "clock")
                    .font(.system(size: 28))
                    .frame(width: 64, height: 64)
                    .background(Color(uiColor: .tertiarySystemFill), in: Circle())
                    .overlay(Circle().strokeBorder(Color(uiColor: .separator)))
                Text("安排任务").font(.title2.weight(.semibold)).padding(.top, 16)
                Text("让 Agent 按日程替你处理重复的工作，不必每次亲自动手。")
                    .font(.subheadline).foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                    .padding(.top, 6)
                LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 16), count: sizeClass == .compact ? 1 : 2),
                          spacing: 16) {
                    ForEach(AutomationTemplate.all) { template in card(template) }
                }
                .padding(.top, 36)
            }
            .frame(maxWidth: 860)
            .padding(.horizontal, 24)
            .padding(.top, 40)
            .padding(.bottom, 32)
            .frame(maxWidth: .infinity)
        }
        .accessibilityIdentifier("automation.gallery")
    }

    private func card(_ template: AutomationTemplate) -> some View {
        Button { onPick(template) } label: {
            HStack(spacing: 16) {
                Text(template.emoji).font(.system(size: 28))
                VStack(alignment: .leading, spacing: 4) {
                    Text(template.title).font(.body.weight(.medium)).foregroundStyle(.primary)
                    Text(template.description).font(.footnote).foregroundStyle(.secondary).lineLimit(2)
                        .multilineTextAlignment(.leading)
                }
                Spacer(minLength: 0)
            }
            .padding(20)
            .frame(maxWidth: .infinity, minHeight: 92, alignment: .leading)
            .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(style: StrokeStyle(lineWidth: 1, dash: [5]))
                .foregroundStyle(Color(uiColor: .separator)))
            .contentShape(RoundedRectangle(cornerRadius: 16))
        }
        .buttonStyle(.plain)
        .hoverEffect(.highlight)
        .accessibilityIdentifier("automation.template." + template.id)
    }
}
