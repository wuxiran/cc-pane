import SwiftUI

/// 任务详情（桌面 `AutomationDetail.tsx`）：头部（日程 / 启用开关 / 立即运行 / 编辑）+ 气泡形式的 Prompt
/// + 引擎 / 工作空间 / 目录标签 + 运行历史时间线。
/// 与桌面的差异：没有「删除」——远程端只开放可逆的停用，删除留在电脑端。
struct AutomationDetailView: View {
    let def: AutomationDef
    let engineLabel: String
    let workspaceName: String
    let runs: [AutomationRun]
    let onToggleEnabled: (Bool) -> Void
    let onRunNow: () -> Void
    let onEdit: () -> Void
    /// iPhone 把操作放进导航栏，详情头部只留标题与开关。
    var compact = false

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 28) {
                    promptBubble
                    runsSection
                    Text("远程只能停用任务（随时可再启用）；删除请在电脑端的「定时任务」里操作。")
                        .font(.footnote).foregroundStyle(.tertiary)
                }
                .frame(maxWidth: 720)
                .padding(.horizontal, 24)
                .padding(.vertical, 24)
                .frame(maxWidth: .infinity)
            }
        }
        .accessibilityIdentifier("automation.detail")
    }

    private var subtitle: String {
        let schedule = AutomationSchedule.describe(def.schedule)
        let next = def.enabled ? "下次运行 \(AutomationSchedule.describeNextRun(def.nextRunAt))" : "已暂停"
        return "\(schedule) · \(next)"
    }

    /// 桌面是 flex-wrap：宽时标题与操作同一行，窄（iPad 竖屏 sheet）时操作换到第二行。
    private var header: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .center, spacing: 14) {
                titleBlock.layoutPriority(1)
                Spacer(minLength: 8)
                controls
            }
            VStack(alignment: .leading, spacing: 10) {
                titleBlock
                HStack(spacing: 14) { controls }
            }
        }
        .padding(.leading, 24)
        // 右侧给弹窗的关闭按钮留位（桌面同样 pr-14）
        .padding(.trailing, compact ? 16 : 60)
        .padding(.vertical, 14)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var titleBlock: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(def.name).font(.title3.weight(.semibold)).lineLimit(1)
            Text(subtitle).font(.subheadline).foregroundStyle(.secondary).lineLimit(1).fixedSize()
        }
    }

    @ViewBuilder private var controls: some View {
        Toggle("启用", isOn: Binding(get: { def.enabled }, set: { onToggleEnabled($0) }))
            .fixedSize()
            .accessibilityIdentifier("automation.enabled")
        if !compact {
            Button(action: onRunNow) { Label("立即运行", systemImage: "play.fill").fixedSize() }
                .buttonStyle(.bordered)
                .accessibilityIdentifier("automation.runNow")
            Button(action: onEdit) { Label("编辑", systemImage: "pencil").fixedSize() }
                .buttonStyle(.borderless)
                .accessibilityIdentifier("automation.edit")
        }
    }

    private var promptBubble: some View {
        VStack(alignment: .trailing, spacing: 8) {
            Text(def.prompt)
                .font(.body)
                .lineSpacing(4)
                .padding(.horizontal, 18)
                .padding(.vertical, 12)
                .background(Color(uiColor: .tertiarySystemFill), in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                .frame(maxWidth: 560, alignment: .trailing)
                .textSelection(.enabled)
            AutomationChipRow(items: chips)
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
    }

    private var chips: [AutomationChip] {
        var out = [AutomationChip(text: engineLabel, symbol: nil, accent: false)]
        if !workspaceName.isEmpty { out.append(AutomationChip(text: workspaceName, symbol: nil, accent: true)) }
        out.append(AutomationChip(text: def.cwd.isEmpty ? "—" : def.cwd, symbol: "folder", accent: false))
        return out
    }

    private var runsSection: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("运行历史").font(.subheadline.weight(.medium)).foregroundStyle(.secondary)
            if runs.isEmpty {
                Text("到点后会在这里出现运行记录；也可以点「立即运行」先试一次。")
                    .font(.footnote).foregroundStyle(.tertiary)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 18)
                    .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(style: StrokeStyle(lineWidth: 1, dash: [4]))
                        .foregroundStyle(Color(uiColor: .separator)))
            } else {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(runs.enumerated()), id: \.element.id) { index, run in
                        RunRow(run: run, last: index == runs.count - 1)
                    }
                }
            }
        }
    }
}

private struct RunRow: View {
    let run: AutomationRun
    let last: Bool

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            VStack(spacing: 0) {
                Circle().fill(run.tone.color).frame(width: 10, height: 10).padding(.top, 4)
                if !last { Rectangle().fill(Color(uiColor: .separator)).frame(width: 1).frame(maxHeight: .infinity) }
            }
            .frame(width: 10)
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 8) {
                    Text(run.label).fontWeight(.medium)
                        .foregroundStyle(run.tone == .danger ? Color.red : .primary)
                    Text(AutomationSchedule.formatMillis(run.startedAt)).foregroundStyle(.tertiary)
                    if let seconds = run.durationSeconds { Text("耗时 \(seconds) 秒").foregroundStyle(.tertiary) }
                    if let reason = run.stopReason { Text(reason).foregroundStyle(.secondary) }
                }
                .font(.footnote)
                if let detail = run.detail {
                    Text(detail).font(.footnote).foregroundStyle(.secondary).textSelection(.enabled)
                }
            }
            .padding(.bottom, last ? 0 : 16)
        }
    }
}

extension AutomationRun.Tone {
    var color: Color {
        switch self {
        case .success: .green
        case .danger: .red
        case .muted: Color(uiColor: .tertiaryLabel)
        }
    }
}

struct AutomationChip: Hashable {
    let text: String
    let symbol: String?
    let accent: Bool
}

/// 右对齐的胶囊标签行（窄屏自动换行）。
private struct AutomationChipRow: View {
    let items: [AutomationChip]

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 6) { chips }
            VStack(alignment: .trailing, spacing: 6) { chips }
        }
    }

    @ViewBuilder private var chips: some View {
        ForEach(items, id: \.self) { chip in
            HStack(spacing: 4) {
                if let symbol = chip.symbol { Image(systemName: symbol).font(.caption2) }
                Text(chip.text).lineLimit(1).truncationMode(.middle)
            }
            .font(.caption)
            .foregroundStyle(chip.accent ? Color.accentColor : .secondary)
            .padding(.horizontal, 8)
            .padding(.vertical, 3)
            .overlay(Capsule().strokeBorder(Color(uiColor: .separator)))
        }
    }
}
