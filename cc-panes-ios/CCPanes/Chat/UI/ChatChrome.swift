import SwiftUI

// 对话面板的外框件：会话栏身份区（桌面 ChatSessionHeader 左半）、空会话首屏（桌面 CompactStartPage 问话）、
// 会话已结束条、回合尾部 meta 行。

/// 会话栏状态：生成中 = spinner + 文案；其余 = 状态点（+ 非就绪时的短文案）。
struct ChatHeaderStatus: Equatable {
    enum Tone: Equatable { case ok, busy, warn, idle, error }
    var tone: Tone
    var text: String?

    var color: Color {
        switch tone {
        case .ok: CT.success
        case .busy: CT.accent
        case .warn: CT.warning
        case .idle: CT.iconInactive
        case .error: CT.danger
        }
    }
}

/// 会话栏左侧：引擎图标（28 框）· 引擎名（13 medium）· 工作目录 chip · 状态。窄屏收掉目录与状态文案。
struct ChatSessionHeaderIdentity: View {
    var title = ""
    let engineId: String
    let cwd: String?
    let status: ChatHeaderStatus
    var narrow = false

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: AcpEngineStyle.symbol(engineId))
                .font(.system(size: 14, weight: .regular))
                .foregroundStyle(CT.textSecondary)
                .frame(width: 24, height: 28)
            VStack(alignment: .leading, spacing: 1) {
                Text(title.isEmpty ? AcpEngineStyle.label(engineId) : title)
                    .font(CT.font(CT.row, .medium))
                    .foregroundStyle(CT.textPrimary)
                    .lineLimit(1)
                HStack(spacing: 6) {
                    statusView
                    if !subtitle.isEmpty {
                        Text(subtitle)
                            .font(CT.font(CT.caption))
                            .foregroundStyle(CT.textTertiary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .combine)
    }

    /// 引擎 · 工作目录；标题就是目录名（没起名的对话）时不重复写目录。
    private var subtitle: String {
        let folder = cwd.map(ChatPaths.baseName) ?? ""
        return [title.isEmpty ? "" : AcpEngineStyle.label(engineId), folder == title ? "" : folder]
            .filter { !$0.isEmpty }.joined(separator: " · ")
    }

    @ViewBuilder private var statusView: some View {
        if status.tone == .busy {
            HStack(spacing: 5) {
                ProgressView().controlSize(.mini).tint(CT.textTertiary)
                if !narrow, let text = status.text {
                    Text(text).font(CT.font(CT.small)).foregroundStyle(CT.textTertiary).fixedSize()
                }
            }
        } else {
            HStack(spacing: 5) {
                Circle().fill(status.color).frame(width: 6, height: 6)
                if let text = status.text {
                    Text(text).font(CT.font(CT.small)).foregroundStyle(CT.textTertiary).lineLimit(1).fixedSize()
                }
            }
        }
    }
}

/// 会话栏右侧的 ghost 图标按钮（桌面 32×32，图标 14）。
struct ChatHeaderIcon: View {
    let symbol: String

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 14, weight: .regular))
            .foregroundStyle(CT.textSecondary)
            .frame(width: 32, height: 32)
            .contentShape(Rectangle())
    }
}

extension ToolbarContent {
    /// iOS 26 起导航栏按钮默认套一层玻璃胶囊；会话栏要的是桌面那种平铺一行。
    @ToolbarContentBuilder func chatPlainToolbarItem() -> some ToolbarContent {
        if #available(iOS 26.0, *) {
            sharedBackgroundVisibility(.hidden)
        } else {
            self
        }
    }
}

/// 空会话首屏（桌面 CompactStartPage 的问话区）：logo + 「你想在 <项目> 中构建什么？」。
struct ChatStartHero: View {
    let engineId: String
    let cwd: String?

    var body: some View {
        VStack(spacing: 16) {
            Image("Logo")
                .resizable()
                .scaledToFit()
                .frame(width: 36, height: 36)
                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                .accessibilityHidden(true)
            if let cwd, !cwd.isEmpty {
                Text(hero(project: ChatPaths.baseName(cwd)))
                    .font(.system(size: 17))
                    .foregroundStyle(CT.textPrimary)
                    .multilineTextAlignment(.center)
                    .accessibilityHint(cwd)
            } else {
                Text("\(AcpEngineStyle.label(engineId)) 已就绪")
                    .font(.system(size: 17))
                    .foregroundStyle(CT.textPrimary)
            }
        }
        .padding(.horizontal, 16)
        .frame(maxWidth: .infinity)
    }

    private func hero(project: String) -> AttributedString {
        var name = AttributedString(project)
        name.underlineStyle = Text.LineStyle(pattern: .dot, color: CT.textTertiary)
        return AttributedString("你想在 ") + name + AttributedString(" 中构建什么？")
    }
}

/// 会话已结束（桌面：虚线框 + 「会话已结束」，代替输入区）。
struct ChatEndedBar: View {
    var body: some View {
        Text("会话已结束")
            .font(CT.font(CT.small))
            .foregroundStyle(CT.textTertiary)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 12)
            .background(CT.inputBg, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(CT.border, style: StrokeStyle(lineWidth: 1, dash: [4, 3]))
            }
    }
}

/// 助手回合尾部的 meta 行：复制本轮回复（桌面 `agent-chat-turn-meta`）。
struct ChatTurnMeta: View {
    let text: String
    @State private var copied = false

    var body: some View {
        Button {
            UIPasteboard.general.string = text
            copied = true
            Task {
                try? await Task.sleep(for: .seconds(1.2))
                copied = false
            }
        } label: {
            Image(systemName: copied ? "checkmark" : "doc.on.doc")
                .font(.system(size: 12))
                .foregroundStyle(CT.textTertiary)
                .frame(width: 24, height: 24)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(copied ? "已复制" : "复制")
    }
}

enum ChatPaths {
    /// 路径最后一段（兼容 Windows 分隔符与结尾斜杠）。
    static func baseName(_ path: String) -> String {
        let trimmed = path.trimmingCharacters(in: CharacterSet(charactersIn: "/\\"))
        let last = trimmed.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init)
        return last ?? path
    }
}
