import SwiftUI

/// 渲染分组：连续的工具调用（同一归属）合进一张「活动」卡，其余条目单独成行。
enum ChatRowGroup: Identifiable {
    case single(ChatItem)
    case tools([ChatItem])

    var id: String {
        switch self {
        case .single(let item): item.id
        case .tools(let items): "tools:" + (items.first?.id ?? "")
        }
    }

    var parentToolCallId: String? {
        switch self {
        case .single(let item): item.parentToolCallId
        case .tools(let items): items.first?.parentToolCallId
        }
    }

    static func build(_ items: [ChatItem]) -> [ChatRowGroup] {
        var groups: [ChatRowGroup] = []
        for item in items {
            guard case .toolCall = item.kind else { groups.append(.single(item)); continue }
            if case .tools(var run) = groups.last, run.first?.parentToolCallId == item.parentToolCallId {
                run.append(item)
                groups[groups.count - 1] = .tools(run)
            } else {
                groups.append(.tools([item]))
            }
        }
        return groups
    }
}

/// 回合排版（桌面 ChatTurnView / reading-column）：回合间距 26（窄 20），用户回合再 +24，回合内块间距 16；
/// 助手回合结束处挂一行 meta（复制本轮回复）。
struct ChatTurnLayout {
    let groups: [ChatRowGroup]
    var generating = false

    static func isUser(_ group: ChatRowGroup) -> Bool {
        if case .single(let item) = group, case .user = item.kind { return true }
        return false
    }

    func spacing(before index: Int, metrics: ChatMetrics) -> CGFloat {
        guard index > 0, index < groups.count else { return 0 }
        if Self.isUser(groups[index]) { return metrics.turnGap + metrics.userTurnExtra }
        if Self.isUser(groups[index - 1]) { return metrics.turnGap }
        return metrics.blockGap
    }

    /// `index` 处若是一个助手回合的最后一组，返回该回合的正文（用于复制）；回合仍在生成 / 没有正文时为 nil。
    func replyEnding(at index: Int) -> String? {
        guard index >= 0, index < groups.count, !Self.isUser(groups[index]) else { return nil }
        let isLast = index == groups.count - 1
        if isLast ? generating : !Self.isUser(groups[index + 1]) { return nil }
        var texts: [String] = []
        var cursor = index
        while cursor >= 0, !Self.isUser(groups[cursor]) {
            if case .single(let item) = groups[cursor], item.parentToolCallId == nil, case .assistant(let text) = item.kind {
                texts.insert(text, at: 0)
            }
            cursor -= 1
        }
        let reply = texts.joined(separator: "\n\n").trimmingCharacters(in: .whitespacesAndNewlines)
        return reply.isEmpty ? nil : reply
    }

    /// 思考块流式时自带状态行，不再叠「正在生成…」。
    var showsGenerating: Bool {
        if case .single(let item) = groups.last, case .thought(_, let done) = item.kind, !done { return false }
        return true
    }
}

/// 一组渲染行。子 agent 产出的条目缩进 + 左侧细线，暗示归属。
struct ChatGroupView: View {
    let group: ChatRowGroup
    let terminals: [String: AcpTerminalOutput]
    var streaming = false

    var body: some View {
        Group {
            switch group {
            case .single(let item): ChatItemView(item: item, terminals: terminals)
            case .tools(let items): ToolActivityCard(items: items, terminals: terminals)
            }
        }
        .padding(.leading, group.parentToolCallId == nil ? 0 : 14)
        .overlay(alignment: .leading) {
            if group.parentToolCallId != nil {
                Rectangle().fill(CT.border).frame(width: 1)
            }
        }
    }
}

/// 一条对话条目的渲染分派。
struct ChatItemView: View {
    let item: ChatItem
    let terminals: [String: AcpTerminalOutput]

    var body: some View {
        switch item.kind {
        case .user(let text):
            UserBubble(text: text,
                       pending: item.promptPending && ((item.echoRemaining ?? "").isEmpty == false || !item.images.isEmpty),
                       failure: item.promptError,
                       origin: item.origin == "mobile" ? nil : item.origin, images: item.images)
        case .assistant(let text):
            MarkdownView(text: text).frame(maxWidth: .infinity, alignment: .leading)
        case .thought(let text, let done): ThoughtRow(text: text, done: done)
        case .toolCall: ToolActivityCard(items: [item], terminals: terminals)
        case .plan(let entries): PlanCard(entries: entries)
        case .image(let mime): NoticeRow(text: "图片 \(mime)", systemImage: "photo")
        case .notice(let text): NoticeRow(text: text)
        }
    }
}

/// 用户消息（桌面 agent-chat-user-message）：右对齐、message-bg 底、圆角 24、15pt（窄 14）。
struct UserBubble: View {
    let text: String
    var pending = false
    /// 发送失败原因（本机 POST 报错）；草稿留在输入框里可重发。
    var failure: String?
    /// 非本机发出的消息标注来源（电脑 / Bot / 其他设备）。
    var origin: String?
    /// 附带的图片：缩略图，点开放大；历史里省略了字节的显示占位。
    var images: [ChatImage] = []
    /// 所在正文列宽（`chatColumn` 注入）；0 = 未知，回落为左侧至少留 56pt。
    @Environment(\.chatColumnWidth) private var columnWidth
    @Environment(\.chatMetrics) private var metrics

    var body: some View {
        HStack {
            Spacer(minLength: columnWidth > 0 ? 0 : 56)
            VStack(alignment: .trailing, spacing: 4) {
                if !images.isEmpty {
                    ChatImageStrip(images: images).opacity(pending ? 0.6 : 1)
                }
                if !text.isEmpty { bubble }
                if let failure {
                    Label("发送失败：\(failure)", systemImage: "exclamationmark.circle.fill")
                        .font(CT.font(CT.caption))
                        .foregroundStyle(CT.danger)
                        .multilineTextAlignment(.trailing)
                        .accessibilityLabel("发送失败，\(failure)。内容仍在输入框，可重新发送")
                } else if pending {
                    Text("发送中…").font(CT.font(CT.caption)).foregroundStyle(CT.textTertiary)
                } else if let origin {
                    Label("来自\(AcpOrigin.label(origin))", systemImage: originSymbol(origin))
                        .font(CT.font(CT.micro))
                        .foregroundStyle(CT.textTertiary)
                        .padding(.trailing, 4)
                }
            }
            .frame(maxWidth: columnWidth > 0
                   ? ChatColumn.bubbleMaxWidth(columnWidth: columnWidth, ratio: metrics.userBubbleRatio) : nil,
                   alignment: .trailing)
        }
    }

    private var bubble: some View {
        Text(text)
            .font(CT.font(metrics.proseSize))
            .lineSpacing(metrics.narrow ? 5 : 7)
            .foregroundStyle(CT.textPrimary)
            .textSelection(.enabled)
            .padding(.horizontal, metrics.narrow ? 14 : 20)
            .padding(.vertical, metrics.narrow ? 10 : 12)
            .background(CT.messageBg, in: RoundedRectangle(cornerRadius: 24, style: .continuous))
            .opacity(pending ? 0.6 : 1)
    }

    private func originSymbol(_ origin: String) -> String {
        switch origin {
        case "desktop": "desktopcomputer"
        case "bot": "person.crop.circle.badge.checkmark"
        case "im": "message"
        default: "iphone"
        }
    }
}

/// 思考块（桌面 ThoughtBlock）：折叠成一行状态，流式中自动展开、收口后自动折叠；用户手动切换过就尊重用户。
struct ThoughtRow: View {
    let text: String
    let done: Bool
    @State private var userChoice: Bool?

    private var expanded: Bool { userChoice ?? !done }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(.snappy) { userChoice = !expanded }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: expanded ? "chevron.down" : "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .frame(width: 14)
                    if done {
                        Image(systemName: "brain").font(.system(size: 12))
                    } else {
                        ProgressView().controlSize(.mini).tint(CT.textTertiary)
                    }
                    Text(done ? "思考过程" : "正在思考…").lineLimit(1)
                    Spacer(minLength: 0)
                }
                .font(CT.font(CT.small))
                .foregroundStyle(CT.textTertiary)
                .frame(minHeight: 32)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(expanded ? "已展开" : "已折叠")
            if expanded {
                ScrollView {
                    Text(text)
                        .font(CT.font(CT.small).italic())
                        .lineSpacing(4)
                        .foregroundStyle(CT.textTertiary)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.vertical, 8)
                        .padding(.leading, 12)
                }
                .frame(maxHeight: 288)
                .fixedSize(horizontal: false, vertical: true)
                .overlay(alignment: .leading) { Rectangle().fill(CT.border).frame(width: 1) }
                .padding(.leading, 7)
            }
        }
    }
}

/// 系统提示（桌面 notice）：居中 11pt icon-inactive，不抢正文视线。
struct NoticeRow: View {
    let text: String
    var systemImage = "info.circle"

    var body: some View {
        Label(text, systemImage: systemImage)
            .labelStyle(NoticeLabelStyle())
            .font(CT.font(CT.caption))
            .foregroundStyle(CT.iconInactive)
            .multilineTextAlignment(.center)
            .frame(maxWidth: .infinity)
    }
}

private struct NoticeLabelStyle: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 4) {
            configuration.icon.imageScale(.small)
            configuration.title
        }
    }
}

/// 计划卡（桌面 plan：overlay 底、圆角 8、12pt 条目 ✓ ▸ ○）。
struct PlanCard: View {
    let entries: [AcpPlanEntry]

    private var done: Int { entries.filter { $0.status == "completed" }.count }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                Image(systemName: "checklist").font(.system(size: 12))
                Text("计划").font(CT.font(CT.small, .medium))
                Spacer()
                Text("\(done)/\(entries.count)").font(CT.font(CT.caption).monospacedDigit())
            }
            .foregroundStyle(CT.iconInactive)
            ForEach(Array(entries.enumerated()), id: \.offset) { _, entry in
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(marker(entry.status)).foregroundStyle(markerColor(entry.status))
                    Text(entry.content)
                        .strikethrough(entry.status == "completed", color: CT.iconInactive)
                        .foregroundStyle(entry.status == "completed" ? CT.iconInactive : CT.textPrimary)
                }
                .font(CT.font(CT.small))
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(CT.overlay, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(CT.border))
        .shadow(color: .black.opacity(0.04), radius: 1, y: 1)
    }

    private func marker(_ status: String?) -> String {
        status == "completed" ? "✓" : status == "in_progress" ? "▸" : "○"
    }

    private func markerColor(_ status: String?) -> Color {
        status == "completed" ? CT.success : status == "in_progress" ? CT.warning : CT.iconInactive
    }
}
