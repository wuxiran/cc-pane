import SwiftUI

/// 「终端」tab 顶部的紧凑提示：「N 个做完未看」，点按只看未读（再点恢复）；右侧「全部已读」。
struct UnreadBar: View {
    let count: Int
    let active: Bool
    let toggle: () -> Void
    let markAllRead: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Button(action: toggle) {
                HStack(spacing: 6) {
                    UnreadDot()
                    Text(count > 0 ? "\(count) 个做完未看" : "没有未看的会话")
                        .font(.subheadline.weight(.medium))
                        .monospacedDigit()
                    Image(systemName: active ? "xmark.circle.fill" : "line.3.horizontal.decrease.circle")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(active ? Color.blue.opacity(0.15) : DK.inset, in: Capsule())
                .contentShape(Capsule())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(active ? "显示全部会话" : "只看 \(count) 个做完未看的会话")
            Spacer(minLength: 4)
            if count > 0 {
                Button("全部已读", action: markAllRead)
                    .font(.subheadline)
                    .buttonStyle(.borderless)
            }
        }
    }
}

/// 列表底部入口：「已归档 N · 稍后提醒 N」。
struct HiddenEntryRow: View {
    let archived: Int
    let snoozed: Int
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                Image(systemName: "archivebox")
                Text(label).monospacedDigit()
                Image(systemName: "chevron.right").font(.caption.weight(.semibold))
            }
            .font(.footnote)
            .foregroundStyle(.secondary)
            .frame(maxWidth: .infinity)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private var label: String {
        [archived > 0 ? "已归档 \(archived)" : "", snoozed > 0 ? "稍后提醒 \(snoozed)" : ""]
            .filter { !$0.isEmpty }.joined(separator: " · ")
    }
}

/// 已归档 / 稍后提醒中的会话：取消归档、取消提醒（会话本身一直在电脑上跑，归档不关它）。
struct HiddenSessionsSheet: View {
    let marks: SessionMarks
    let groups: [MirrorGroup]
    let computerName: (String) -> String?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let hidden = marks.book.hidden(in: groups, now: .now)
        NavigationStack {
            List {
                if !hidden.snoozed.isEmpty {
                    Section("稍后提醒") {
                        ForEach(hidden.snoozed) { item in
                            itemRow(item, detail: item.mark.snoozedUntil.map(remindText))
                                .swipeActions {
                                    Button("现在显示", systemImage: "bell") {
                                        marks.snooze(item.computerId, item.card.sessionId, until: nil)
                                    }
                                    .tint(.indigo)
                                }
                                .contextMenu {
                                    Button("现在显示", systemImage: "bell") {
                                        marks.snooze(item.computerId, item.card.sessionId, until: nil)
                                    }
                                }
                        }
                    }
                }
                if !hidden.archived.isEmpty {
                    Section("已归档") {
                        ForEach(hidden.archived) { item in
                            itemRow(item, detail: nil)
                                .swipeActions {
                                    Button("取消归档", systemImage: "tray.and.arrow.up") {
                                        marks.setArchived(item.computerId, item.card.sessionId, false)
                                    }
                                    .tint(.blue)
                                }
                                .contextMenu {
                                    Button("取消归档", systemImage: "tray.and.arrow.up") {
                                        marks.setArchived(item.computerId, item.card.sessionId, false)
                                    }
                                }
                        }
                    }
                }
            }
            .overlay {
                if hidden.archived.isEmpty && hidden.snoozed.isEmpty {
                    ContentUnavailableView("没有收起的会话", systemImage: "archivebox")
                }
            }
            .navigationTitle("已收起")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("完成") { dismiss() } }
            }
        }
        .presentationDetents([.medium, .large])
    }

    private func itemRow(_ item: SessionMarkBook.Marked, detail: String?) -> some View {
        HStack(spacing: 10) {
            CLIGlyph(tool: item.card.cliTool, size: 28)
            VStack(alignment: .leading, spacing: 2) {
                Text(item.card.displayTitle).font(.body.weight(.medium)).lineLimit(1)
                let meta = [computerName(item.computerId), item.card.projectName, detail]
                    .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
                if !meta.isEmpty {
                    Text(meta).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
            }
            Spacer(minLength: 4)
            PhaseDot(phase: item.card.phase, size: 8)
        }
    }

    private func remindText(_ date: Date) -> String {
        let style = Date.FormatStyle(date: Calendar.current.isDateInToday(date) ? .omitted : .abbreviated,
                                     time: .shortened)
        return date.formatted(style) + " 提醒"
    }
}

/// 「稍后提醒 › 自定义…」：选一个时间。
struct CustomSnoozeSheet: View {
    let title: String
    let onPick: (Date) -> Void
    @State private var date = Date.now.addingTimeInterval(2 * 3600)
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    DatePicker("提醒时间", selection: $date, in: Date.now..., displayedComponents: [.date, .hourAndMinute])
                        .datePickerStyle(.graphical)
                } footer: {
                    Text("到点前「\(title)」不在列表里显示，到点后重新出现并标为未看。")
                }
            }
            .navigationTitle("稍后提醒")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("确定") {
                        onPick(date)
                        dismiss()
                    }
                }
            }
        }
        .presentationDetents([.large])
    }
}
