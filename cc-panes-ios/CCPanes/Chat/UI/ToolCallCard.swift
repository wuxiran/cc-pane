import SwiftUI

/// 工具活动（桌面 ToolCallGroup）：单个调用直接是一张工具卡；连续 ≥2 个折叠成
/// 「调用了 N 个工具 · 进行中 x · 失败 y」，有调用在跑时自动展开、全部结束后自动折叠；用户手动切换过就尊重用户。
struct ToolActivityCard: View {
    let items: [ChatItem]
    let terminals: [String: AcpTerminalOutput]
    @Environment(\.chatToolFold) private var fold
    @State private var userChoice: Bool?

    private var calls: [(id: String, call: AcpToolCall)] {
        items.compactMap { item in
            if case .toolCall(let call) = item.kind { return (item.id, call) }
            return nil
        }
    }

    var body: some View {
        let calls = self.calls
        if calls.count == 1, let only = calls.first {
            ToolCallRow(call: only.call, terminals: terminals)
        } else {
            group(calls)
        }
    }

    private func group(_ calls: [(id: String, call: AcpToolCall)]) -> some View {
        let summary = ToolGroupSummary(calls.map(\.call))
        let expanded = userChoice ?? (summary.running > 0)
        return VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(.snappy) { userChoice = !expanded }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: expanded ? "chevron.down" : "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(CT.iconInactive)
                        .frame(width: 14)
                    if summary.running > 0 {
                        ProgressView().controlSize(.mini).tint(CT.iconInactive)
                    } else {
                        Image(systemName: "wrench.adjustable").font(.system(size: 12)).foregroundStyle(CT.iconInactive)
                    }
                    Text("调用了 \(summary.total) 个工具").lineLimit(1)
                    Spacer(minLength: 4)
                    if summary.running > 0 {
                        Text("进行中 \(summary.running)").monospacedDigit().foregroundStyle(CT.warning)
                    }
                    if summary.failed > 0 {
                        Text("失败 \(summary.failed)").monospacedDigit().foregroundStyle(CT.danger)
                    }
                }
                .font(CT.font(CT.small))
                .foregroundStyle(CT.textSecondary)
                .frame(minHeight: 32)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(expanded ? "已展开" : "已折叠")
            if expanded {
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(calls, id: \.id) { entry in
                        ToolCallRow(call: entry.call, terminals: terminals)
                    }
                }
                .padding(.leading, 16)
                .overlay(alignment: .leading) { Rectangle().fill(CT.border).frame(width: 1) }
                .padding(.leading, 7)
                .transition(.opacity)
            }
        }
        .onChange(of: fold) { _, signal in
            if signal.seq > 0 { userChoice = signal.expanded }
        }
    }
}

/// 工具组摘要计数。
struct ToolGroupSummary: Equatable {
    var total: Int
    var running: Int
    var failed: Int

    init(_ calls: [AcpToolCall]) {
        total = calls.count
        running = calls.filter { $0.status == nil || $0.status == "pending" || $0.status == "in_progress" }.count
        failed = calls.filter { $0.status == "failed" }.count
    }
}

/// 单张工具卡（桌面 ToolCallCard）：无边框透明底，头 = chevron + 类别图标 + 标题 12pt + 状态；
/// 展开区左缩进 + 左侧 1px 细线，入参 / 输出 / diff / 终端输出为 11pt 等宽小块。
struct ToolCallRow: View {
    let call: AcpToolCall
    let terminals: [String: AcpTerminalOutput]
    @Environment(\.chatToolFold) private var fold
    @State private var expanded = false

    private var hasBody: Bool {
        call.rawInput != nil || !call.renderedContent.isEmpty || !call.locations.isEmpty
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                guard hasBody else { return }
                withAnimation(.snappy) { expanded.toggle() }
            } label: {
                header
            }
            .buttonStyle(.plain)
            if expanded && hasBody {
                details
                    .padding(.leading, 16)
                    .padding(.vertical, 4)
                    .overlay(alignment: .leading) { Rectangle().fill(CT.border).frame(width: 1) }
                    .padding(.leading, 7)
                    .padding(.bottom, 6)
                    .transition(.opacity)
            }
        }
        .onChange(of: fold) { _, signal in
            if signal.seq > 0 { expanded = signal.expanded }
        }
    }

    private var header: some View {
        HStack(spacing: 8) {
            Group {
                if hasBody {
                    Image(systemName: expanded ? "chevron.down" : "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                } else {
                    Color.clear
                }
            }
            .frame(width: 14)
            Image(systemName: kindSymbol)
                .font(.system(size: 12))
                .frame(width: 14)
            Text(call.displayTitle)
                .font(CT.font(CT.small))
                .foregroundStyle(CT.textSecondary)
                .lineLimit(1)
                .truncationMode(.middle)
            Spacer(minLength: 4)
            statusIcon
        }
        .foregroundStyle(CT.iconInactive)
        .frame(minHeight: 32)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityValue(AcpToolCall.statusLabel(call.status))
    }

    @ViewBuilder private var statusIcon: some View {
        switch call.status {
        case "in_progress":
            ProgressView().controlSize(.mini).tint(CT.iconInactive)
        case "completed":
            Image(systemName: "checkmark").font(.system(size: 11, weight: .semibold)).foregroundStyle(CT.success)
        case "failed":
            Image(systemName: "xmark").font(.system(size: 11, weight: .semibold)).foregroundStyle(CT.danger)
        default:
            Circle().fill(CT.iconInactive).frame(width: 6, height: 6)
        }
    }

    @ViewBuilder private var details: some View {
        VStack(alignment: .leading, spacing: 6) {
            if !call.locations.isEmpty {
                ChatFlowRow(items: call.locations) { location in
                    HStack(spacing: 4) {
                        Image(systemName: "mappin").font(.system(size: 9))
                        Text(location).lineLimit(1).truncationMode(.head)
                    }
                    .font(CT.mono(CT.caption))
                    .foregroundStyle(CT.iconInactive)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .overlay(RoundedRectangle(cornerRadius: 4, style: .continuous).strokeBorder(CT.border))
                }
            }
            if call.renderedContent.isEmpty, let input = call.rawInput {
                monospaced(input.compactText, lineLimit: 12)
            }
            ForEach(Array(call.renderedContent.enumerated()), id: \.offset) { _, piece in
                pieceView(piece)
            }
        }
    }

    @ViewBuilder private func pieceView(_ piece: ToolContentPiece) -> some View {
        switch piece {
        case .text(let text): monospaced(text, lineLimit: 30)
        case .unknown(let text): Text(text).font(CT.font(CT.caption)).foregroundStyle(CT.textTertiary)
        case .diff(let path, let old, let new): DiffPreview(path: path, lines: ToolContentPiece.diffLines(old: old, new: new))
        case .terminal(let id):
            if let output = terminals[id] {
                monospaced(output.output + (output.exitCode.map { "\n[退出码 \($0)]" } ?? ""), lineLimit: 30)
            } else {
                Text("终端 \(id)：等待输出…").font(CT.font(CT.caption)).foregroundStyle(CT.textTertiary)
            }
        }
    }

    private func monospaced(_ text: String, lineLimit: Int) -> some View {
        Text(text)
            .font(CT.mono(CT.caption))
            .foregroundStyle(CT.textPrimary)
            .lineLimit(lineLimit)
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .background(CT.hover, in: RoundedRectangle(cornerRadius: 4, style: .continuous))
    }

    private var kindSymbol: String {
        switch call.kind {
        case "read": "doc.text"
        case "edit": "pencil"
        case "delete": "trash"
        case "move": "arrow.right"
        case "search": "magnifyingglass"
        case "execute": "terminal"
        case "think": "brain"
        case "fetch": "globe"
        default: "wrench"
        }
    }
}

/// diff 块（桌面 DiffBlockView 回落形态）：标题条 + 行级 +/- 叠色。
struct DiffPreview: View {
    let path: String
    let lines: [DiffLine]

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("diff · \(path)")
                .font(CT.mono(CT.caption))
                .foregroundStyle(CT.iconInactive)
                .lineLimit(1).truncationMode(.head)
                .padding(.horizontal, 8).padding(.vertical, 4)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(CT.hover)
            ScrollView(.horizontal, showsIndicators: false) {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(lines.prefix(60).enumerated()), id: \.offset) { _, line in
                        Text("\(String(line.sign)) \(line.text)")
                            .font(CT.mono(CT.caption))
                            .foregroundStyle(line.sign == "+" ? CT.success : line.sign == "-" ? CT.danger : CT.textSecondary)
                            .fixedSize()
                            .padding(.horizontal, 8)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(line.sign == "+" ? CT.statusBg(CT.success) : line.sign == "-" ? CT.statusBg(CT.danger) : .clear)
                    }
                }
                .padding(.vertical, 4)
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: 4, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 4, style: .continuous).strokeBorder(CT.border))
    }
}

/// 简单流式换行布局（位置 chip）。
struct ChatFlowRow<Item: Hashable, Content: View>: View {
    let items: [Item]
    @ViewBuilder let content: (Item) -> Content

    var body: some View {
        ChatFlowLayout(spacing: 4) {
            ForEach(items, id: \.self) { content($0) }
        }
    }
}

struct ChatFlowLayout: Layout {
    var spacing: CGFloat = 4

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? .infinity
        var x: CGFloat = 0, y: CGFloat = 0, rowHeight: CGFloat = 0, maxX: CGFloat = 0
        for view in subviews {
            let size = view.sizeThatFits(ProposedViewSize(width: width, height: nil))
            if x > 0, x + size.width > width { x = 0; y += rowHeight + spacing; rowHeight = 0 }
            x += size.width + spacing
            maxX = max(maxX, x - spacing)
            rowHeight = max(rowHeight, size.height)
        }
        return CGSize(width: min(maxX, width), height: y + rowHeight)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX, y = bounds.minY, rowHeight: CGFloat = 0
        for view in subviews {
            let size = view.sizeThatFits(ProposedViewSize(width: bounds.width, height: nil))
            if x > bounds.minX, x + size.width > bounds.maxX { x = bounds.minX; y += rowHeight + spacing; rowHeight = 0 }
            view.place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(width: min(size.width, bounds.width), height: size.height))
            x += size.width + spacing
            rowHeight = max(rowHeight, size.height)
        }
    }
}
