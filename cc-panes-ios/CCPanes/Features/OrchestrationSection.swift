import SwiftUI

extension WorkerState {
    var color: Color {
        switch self {
        case .waiting: .orange
        case .running: .blue
        case .idle: .green
        case .done: .teal
        case .failed: .red
        case .gone: .gray
        }
    }

    /// 映射到卡片相位（相位点 / 呼吸光晕复用）。
    var phase: SessionPhase {
        switch self {
        case .waiting: .waiting
        case .running: .running
        case .idle, .done: .idle
        case .failed, .gone: .exited
        }
    }
}

/// 「编排」卡：一个 master（或「master 已结束」/「直接派发」）+ 汇总；展开列出 worker。
/// 点 master 行打开 master（终端或 Agent 对话），点 worker 行打开 worker 终端。
struct OrchestrationGroupCard: View {
    let group: OrchestrationGroup
    let expanded: Bool
    let onToggle: () -> Void
    let onOpen: (MirrorCard) -> Void
    /// 多电脑时标出所属电脑。
    var computerName: String? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                Button { if let master = group.master { onOpen(master) } else { onToggle() } } label: {
                    header
                }
                .buttonStyle(.plain)
                .accessibilityHint(masterHint)
                Button(action: onToggle) {
                    Image(systemName: "chevron.down")
                        .font(.caption.weight(.bold))
                        .foregroundStyle(.secondary)
                        .rotationEffect(.degrees(expanded ? 0 : -90))
                        .frame(width: 32, height: 32)
                        .background(DK.inset, in: Circle())
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(expanded ? "收起 worker" : "展开 worker")
            }
            if expanded {
                VStack(spacing: 2) {
                    ForEach(group.workers) { worker in workerRow(worker) }
                }
                .padding(.top, 10)
            }
        }
        .cardSurface(stroke: group.counts.waiting > 0 ? Color.orange.opacity(0.8) : nil)
    }

    private var masterHint: String {
        guard let master = group.master else { return "展开 worker 列表" }
        return master.isAgentChat ? "打开 master 对话" : "打开 master 终端"
    }

    private var header: some View {
        HStack(spacing: 12) {
            if let master = group.master {
                CLIGlyph(tool: master.cliTool, size: 36)
                    .overlay(alignment: .bottomTrailing) {
                        Image(systemName: "crown.fill")
                            .font(.system(size: 8, weight: .bold))
                            .foregroundStyle(.white)
                            .frame(width: 16, height: 16)
                            .background(Color.accentColor, in: Circle())
                            .overlay(Circle().strokeBorder(DK.card, lineWidth: 1.5))
                            .offset(x: 5, y: 5)
                            .accessibilityHidden(true)
                    }
            } else {
                Image(systemName: group.kind == .direct ? "paperplane" : "person.crop.circle.badge.xmark")
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(.secondary)
                    .frame(width: 36, height: 36)
                    .background(DK.inset, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            }
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(group.title)
                        .font(.headline)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    if let master = group.master {
                        PhaseCapsule(phase: master.phase)
                    } else if let note = group.statusNote {
                        Text(note)
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(DK.inset, in: Capsule())
                            .fixedSize()
                    }
                }
                Text([computerName, group.counts.summary].compactMap { $0 }.joined(separator: " · "))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }
            Spacer(minLength: 0)
        }
        .contentShape(Rectangle())
    }

    @ViewBuilder private func workerRow(_ worker: OrchestrationWorker) -> some View {
        let content = HStack(spacing: 10) {
            PhaseDot(phase: worker.state.phase, size: 7)
            VStack(alignment: .leading, spacing: 1) {
                Text(worker.title)
                    .font(.subheadline)
                    .lineLimit(1)
                    .truncationMode(.middle)
                if let ago = shortRelative(worker.binding.updatedDate) {
                    Text(ago).font(.caption2).foregroundStyle(.tertiary)
                }
            }
            Spacer(minLength: 6)
            Text(worker.state.label)
                .font(.caption.weight(.semibold))
                .foregroundStyle(worker.state.color)
            if worker.card != nil {
                Image(systemName: "chevron.right")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(.tertiary)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(DK.inset.opacity(0.6), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .contentShape(Rectangle())
        if let card = worker.card {
            Button { onOpen(card) } label: { content }
                .buttonStyle(.plain)
                .accessibilityHint("打开 worker 终端")
        } else {
            content.opacity(0.6)
        }
    }
}

/// 终端卡上的「↑ master 标题」小标：点按跳到 master 终端。
struct MasterChip: View {
    let title: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 3) {
                Image(systemName: "arrow.up")
                    .font(.system(size: 9, weight: .bold))
                Text(title)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            .font(.caption2.weight(.semibold))
            .foregroundStyle(Color.accentColor)
            .padding(.horizontal, 7)
            .padding(.vertical, 3)
            .background(Color.accentColor.opacity(0.12), in: Capsule())
            .frame(maxWidth: 200, alignment: .leading)
        }
        .buttonStyle(.borderless)
        .accessibilityLabel("由 \(title) 派发，打开 master")
    }
}
