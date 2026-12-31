import SwiftUI

/// 新建 / 编辑一条定时：要发的话 → 什么时候 → 接下来几次 → 更多选项。
struct TabScheduleEditorView: View {
    let target: TabScheduleTarget
    /// nil = 新建。
    let schedule: TabSchedule?
    let model: TabSchedulesModel
    let onSaved: () -> Void
    @State private var draft: TabScheduleDraft
    @State private var preview: TabSchedulePreview?
    @State private var previewError: String?
    @State private var saving = false
    @State private var problem: String?
    @State private var more: Bool

    init(target: TabScheduleTarget, schedule: TabSchedule?, model: TabSchedulesModel, onSaved: @escaping () -> Void) {
        self.target = target
        self.schedule = schedule
        self.model = model
        self.onSaved = onSaved
        let draft = schedule.map { TabScheduleDraft($0) } ?? TabScheduleDraft()
        _draft = State(initialValue: draft)
        _more = State(initialValue: draft.options != TabScheduleOptions() || !draft.name.isEmpty)
    }

    var body: some View {
        Form {
            Section {
                TextField(target.isShell ? "例如 npm test" : "例如：继续检查 CI", text: $draft.prompt, axis: .vertical)
                    .lineLimit(2...8)
                    .font(target.isShell ? .body.monospaced() : .body)
                    .textInputAutocapitalization(target.isShell ? .never : .sentences)
                    .autocorrectionDisabled(target.isShell)
                    .accessibilityIdentifier("tabSchedule.prompt")
            } header: {
                Text(target.isShell ? "要执行的命令" : "要发送的话")
            } footer: {
                Text(target.isShell ? "到点在「\(target.title)」里直接执行这条命令。" : "到点发给「\(target.title)」，和你自己发的一样。")
            }
            ruleSection
            previewSection
            moreSection
        }
        .navigationTitle(schedule == nil ? "新建定时任务" : "编辑定时任务")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .confirmationAction) {
                if saving {
                    ProgressView()
                } else {
                    Button("保存", action: save).disabled(!draft.canSave).accessibilityIdentifier("tabSchedule.save")
                }
            }
        }
        .alert("没有保存", isPresented: Binding(get: { problem != nil }, set: { if !$0 { problem = nil } })) {
            Button("好") {}
        } message: {
            Text(problem ?? "")
        }
        .task(id: PreviewKey(rule: draft.rule, options: draft.options)) { await loadPreview() }
    }

    private struct PreviewKey: Equatable {
        var rule: TabScheduleRule
        var options: TabScheduleOptions
    }

    // MARK: - 规则

    private var ruleSection: some View {
        Section {
            Picker("重复", selection: $draft.kind) {
                ForEach(TabScheduleDraft.Kind.allCases) { Text($0.label).tag($0) }
            }
            .accessibilityIdentifier("tabSchedule.kind")
            switch draft.kind {
            case .interval:
                HStack {
                    Text("每")
                    TextField("间隔", value: $draft.every, format: .number.grouping(.never))
                        .keyboardType(.numberPad)
                        .multilineTextAlignment(.center)
                        .padding(.vertical, 6)
                        .frame(width: 64)
                        .background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
                    Picker("单位", selection: $draft.unit) {
                        Text("分钟").tag(TabScheduleRule.Unit.minutes)
                        Text("小时").tag(TabScheduleRule.Unit.hours)
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                }
                WeekdayPicker(title: "只在这几天（不选 = 每天）", days: $draft.intervalDays)
            case .weekly:
                WeekdayPicker(title: "星期", days: $draft.weekdays)
            case .monthly:
                Picker("日期", selection: $draft.monthDay) {
                    ForEach(1...31, id: \.self) { Text("\($0) 日").tag($0) }
                }
            case .once:
                DatePicker("时间", selection: onceBinding, displayedComponents: [.date, .hourAndMinute])
            case .cron:
                TextField("分 时 日 月 周", text: $draft.cron)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .font(.body.monospaced())
            case .daily, .workdays:
                EmptyView()
            }
            if draft.kind.usesTimes { timesRows }
        } header: {
            Text("什么时候")
        } footer: {
            VStack(alignment: .leading, spacing: 4) {
                Text("时间按电脑的本地时间。")
                if draft.kind == .monthly && draft.monthDay > 28 { Text("没有这一天的月份会跳过。") }
            }
        }
    }

    @ViewBuilder private var timesRows: some View {
        ForEach(draft.times.indices, id: \.self) { index in
            HStack {
                DatePicker(index == 0 ? "时间" : "时间 \(index + 1)", selection: timeBinding(index), displayedComponents: .hourAndMinute)
                if draft.times.count > 1 {
                    Button("去掉这个时间", systemImage: "minus.circle.fill") { draft.times.remove(at: index) }
                        .labelStyle(.iconOnly)
                        .foregroundStyle(.red)
                        .buttonStyle(.borderless)
                }
            }
        }
        Button("再加一个时间", systemImage: "plus.circle") { draft.times.append(draft.times.last ?? "09:00") }
    }

    // MARK: - 预览

    private var previewSection: some View {
        Section {
            if let error = draft.ruleProblem ?? previewError {
                Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.orange).font(.footnote)
            } else if let preview {
                if preview.dates.isEmpty {
                    Text("按这个规则不会再触发").foregroundStyle(.orange)
                }
                ForEach(Array(preview.dates.enumerated()), id: \.offset) { _, date in
                    Text(TabScheduleText.time(date)).monospacedDigit()
                }
            } else {
                ProgressView()
            }
        } header: {
            Text("接下来")
        } footer: {
            Text("\(TabScheduleText.summary(draft.rule, draft.options))\n这里已换算成\(BuildTarget.deviceNoun)上的时间。")
        }
    }

    private func loadPreview() async {
        guard draft.ruleProblem == nil else { return }
        // 连续改动时只问最后一次
        try? await Task.sleep(for: .milliseconds(350))
        guard !Task.isCancelled else { return }
        do {
            let next = try await model.preview(draft)
            guard !Task.isCancelled else { return }
            preview = next
            previewError = nil
        } catch {
            guard !Task.isCancelled else { return }
            previewError = error.localizedDescription
        }
    }

    // MARK: - 更多

    private var moreSection: some View {
        Section {
            DisclosureGroup("更多选项", isExpanded: $more) {
                TextField("名称（可不填）", text: $draft.name)
                if draft.kind != .once {
                    Toggle("只在一段时间内运行", isOn: $draft.windowOn)
                    if draft.windowOn {
                        DatePicker("从", selection: textBinding(\.windowStart), displayedComponents: .hourAndMinute)
                        DatePicker("到", selection: textBinding(\.windowEnd), displayedComponents: .hourAndMinute)
                    }
                    Toggle("到某天为止", isOn: endDateOn)
                    if draft.endDate != nil {
                        DatePicker("最后一天", selection: endDateBinding, displayedComponents: .date)
                    }
                    Toggle("限制次数", isOn: Binding(get: { draft.maxRuns != nil }, set: { draft.maxRuns = $0 ? 10 : nil }))
                    if let max = draft.maxRuns {
                        Stepper("最多 \(max) 次", value: Binding(get: { max }, set: { draft.maxRuns = $0 }), in: 1...9999)
                    }
                }
                Picker("电脑睡着或没开时错过", selection: $draft.missed) {
                    Text("醒来补一次").tag(TabScheduleOptions.Missed.catchUp)
                    Text("跳过").tag(TabScheduleOptions.Missed.skip)
                }
                Picker("到点时正在忙", selection: $draft.overlap) {
                    Text("跳过这次").tag(TabScheduleOptions.Overlap.skip)
                    Text("空下来再发").tag(TabScheduleOptions.Overlap.queue)
                }
            }
        }
    }

    // MARK: - 选择器 ↔ 文本

    private func timeBinding(_ index: Int) -> Binding<Date> {
        Binding(get: {
            (draft.times.indices.contains(index) ? TabScheduleDraft.parseTime(draft.times[index]) : nil) ?? .now
        }, set: { if draft.times.indices.contains(index) { draft.times[index] = TabScheduleDraft.time($0) } })
    }

    private func textBinding(_ key: WritableKeyPath<TabScheduleDraft, String>) -> Binding<Date> {
        Binding(get: { TabScheduleDraft.parseTime(draft[keyPath: key]) ?? .now },
                set: { draft[keyPath: key] = TabScheduleDraft.time($0) })
    }

    private var onceBinding: Binding<Date> {
        Binding(get: { TabScheduleDraft.parseOnce(draft.onceAt) ?? .now }, set: { draft.onceAt = TabScheduleDraft.wallClock($0) })
    }

    private var endDateOn: Binding<Bool> {
        Binding(get: { draft.endDate != nil }, set: { on in
            draft.endDate = on ? TabScheduleDraft.day(Calendar.current.date(byAdding: .day, value: 7, to: .now) ?? .now) : nil
        })
    }

    private var endDateBinding: Binding<Date> {
        Binding(get: { draft.endDate.flatMap { TabScheduleDraft.parseDay($0) } ?? .now },
                set: { draft.endDate = TabScheduleDraft.day($0) })
    }

    private func save() {
        saving = true
        Task {
            defer { saving = false }
            do {
                try await model.save(draft, id: schedule?.id, target: target)
                onSaved()
            } catch {
                problem = error.localizedDescription
            }
        }
    }
}

/// 一排星期圆钮（周一在前）。
private struct WeekdayPicker: View {
    let title: String
    @Binding var days: Set<Int>

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title).font(.subheadline).foregroundStyle(.secondary)
            HStack(spacing: 6) {
                ForEach([1, 2, 3, 4, 5, 6, 0], id: \.self) { day in
                    let on = days.contains(day)
                    Button {
                        if on { days.remove(day) } else { days.insert(day) }
                    } label: {
                        Text(String(AutomationSchedule.weekdayLabels[day].suffix(1)))
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(on ? Color.white : Color.primary)
                            .frame(maxWidth: 40, minHeight: 36)
                            .background(on ? Color.accentColor : Color(uiColor: .tertiarySystemFill), in: Capsule())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(AutomationSchedule.weekdayLabels[day])
                    .accessibilityAddTraits(on ? .isSelected : [])
                }
            }
        }
        .padding(.vertical, 4)
    }
}
