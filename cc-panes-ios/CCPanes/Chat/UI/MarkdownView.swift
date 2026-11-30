import SwiftUI

/// Markdown 渲染（MarkdownParser 分块 + 行内 AttributedString），版式对齐桌面 `.agent-chat-prose`：
/// 正文 15pt / 行高 1.8（窄 14pt）、标题 600 字重按 1.45 / 1.25 / 1.08em、列表符号用 secondary、
/// 引用左 2pt 竖线、行内代码 message-bg 底、代码块描边 + 圆角 12 + 13pt。
struct MarkdownView: View {
    let text: String
    @Environment(\.chatMetrics) private var metrics

    var body: some View {
        let blocks = MarkdownParser.parse(text)
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { index, block in
                blockView(block)
                    .padding(.top, index == 0 ? 0 : Self.gap(before: block, after: blocks[index - 1], size: size))
            }
        }
        .foregroundStyle(CT.textPrimary)
        .tint(CT.accent)
        .textSelection(.enabled)
    }

    private var size: CGFloat { metrics.proseSize }

    /// 块间距：段落 1em、标题上 1.4em、相邻列表项 .3em、代码块 1em。
    static func gap(before block: MarkdownBlock, after previous: MarkdownBlock, size: CGFloat) -> CGFloat {
        switch (previous, block) {
        case (.bullet, .bullet): size * 0.3
        case (_, .heading): size * 1.3
        case (.heading, _): size * 0.6
        default: size * 0.9
        }
    }

    @ViewBuilder private func blockView(_ block: MarkdownBlock) -> some View {
        switch block {
        case .heading(let level, let text):
            Text(styled(text, size: size))
                .font(.system(size: size * (level <= 1 ? 1.45 : level == 2 ? 1.25 : level <= 4 ? 1.08 : 1), weight: .semibold))
                .lineSpacing(size * 0.3)
        case .paragraph(let text):
            Text(styled(text, size: size)).font(CT.font(size)).lineSpacing(size * 0.6)
        case .bullet(let text, let ordered):
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(ordered.map { "\($0)." } ?? "•").foregroundStyle(CT.textSecondary).monospacedDigit()
                Text(styled(text, size: size)).lineSpacing(size * 0.6)
            }
            .font(CT.font(size))
            .padding(.leading, size * 0.4)
        case .quote(let text):
            Text(styled(text, size: size))
                .font(CT.font(size))
                .lineSpacing(size * 0.6)
                .foregroundStyle(CT.textSecondary)
                .padding(.leading, size)
                .overlay(alignment: .leading) { Rectangle().fill(CT.border).frame(width: 2) }
        case .code(let language, let text):
            CodeBlockView(language: language, text: text)
        case .rule:
            Rectangle().fill(CT.border).frame(height: 1).padding(.vertical, size * 0.5)
        }
    }
}

/// 行内代码：等宽 .88em + message-bg 底，和正文区分开。
private func styled(_ text: String, size: CGFloat) -> AttributedString {
    var attributed = MarkdownParser.inline(text)
    for run in attributed.runs {
        if run.inlinePresentationIntent?.contains(.code) == true {
            attributed[run.range].backgroundColor = CT.messageBg
            attributed[run.range].font = .system(size: size * 0.88, design: .monospaced)
        }
        if run.link != nil {
            attributed[run.range].underlineStyle = .single
        }
    }
    return attributed
}

/// 代码块（桌面 prose pre）：描边 + 圆角 12 + message-bg 底、13pt 等宽、横向滚动；右上角复制。
struct CodeBlockView: View {
    let language: String?
    let text: String
    @State private var copied = false

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            Text(text)
                .font(CT.mono(13))
                .lineSpacing(13 * 0.5)
                .foregroundStyle(CT.textPrimary)
                .fixedSize(horizontal: true, vertical: false)
                .padding(.horizontal, 18)
                .padding(.vertical, 16)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(CT.messageBg, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(CT.border))
        .overlay(alignment: .topTrailing) {
            Button {
                UIPasteboard.general.string = text
                copied = true
                Task {
                    try? await Task.sleep(for: .seconds(1.2))
                    copied = false
                }
            } label: {
                Image(systemName: copied ? "checkmark" : "doc.on.doc")
                    .font(.system(size: 11))
                    .foregroundStyle(CT.textTertiary)
                    .frame(width: 28, height: 28)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .padding(4)
            .accessibilityLabel(language.map { "复制 \($0) 代码" } ?? "复制代码")
        }
    }
}
