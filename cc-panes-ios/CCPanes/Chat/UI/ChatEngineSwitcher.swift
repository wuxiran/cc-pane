import SwiftUI

/// 会话栏左侧的引擎身份区兼「切换引擎」入口（桌面 ChatEngineSwitch）：点开列出电脑端可用的其他
/// ACP 引擎，选中即自动做上下文交接（`AcpChatSession.switchEngine`）。生成中 / 有待处理请求 / 只读时
/// 只显示身份不可点。
struct ChatEngineSwitcher: View {
    let session: AcpChatSession
    /// 当前对话标题（新对话横幅「回到原对话」用）。
    let title: String
    let engineId: String
    let cwd: String?
    let status: ChatHeaderStatus
    var narrow = false
    /// 换引擎成功：由页面打开新对话。
    let onSwitched: (AcpEngineInfo, ChatHandoffResult) -> Void
    @State private var open = false
    @State private var engines: [AcpEngineInfo]?

    var body: some View {
        Button { open = true } label: {
            HStack(spacing: 4) {
                ChatSessionHeaderIdentity(title: title, engineId: engineId, cwd: cwd, status: status, narrow: narrow)
                if session.switchingEngine {
                    ProgressView().controlSize(.mini)
                } else if session.canSwitchEngine {
                    Image(systemName: "chevron.down")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(CT.textTertiary)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        // 不用 disabled：那会把标题也一起变淡
        .allowsHitTesting(session.canSwitchEngine)
        .accessibilityLabel("\(title)，切换引擎，当前 \(AcpEngineStyle.label(engineId, engines: engines ?? []))")
        .accessibilityHint(session.canSwitchEngine ? "换到另一个引擎继续本对话，会带上之前的上下文" : "生成中或有待处理的请求时不能切换")
        .chatPopover(isPresented: $open) { menu }
    }

    private var menu: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("换到另一个引擎继续本对话（上下文交接）")
                .font(CT.font(CT.caption))
                .foregroundStyle(CT.textTertiary)
                .padding(.horizontal, 8)
                .padding(.vertical, 6)
            if let engines {
                let targets = ChatHandoff.targets(engines, current: engineId)
                if targets.isEmpty {
                    ChatPopoverRow(title: "没有其他可用引擎", disabled: true) {}
                }
                ForEach(targets, id: \.id) { engine in
                    ChatPopoverRow(symbol: AcpEngineStyle.symbol(engine.id), title: engine.label) {
                        open = false
                        Task {
                            if let result = await session.switchEngine(to: engine, sourceTitle: title) {
                                onSwitched(engine, result)
                            }
                        }
                    }
                }
            } else {
                HStack(spacing: 6) {
                    ProgressView().controlSize(.small)
                    Text("正在读取引擎列表…").font(CT.font(CT.small)).foregroundStyle(CT.textTertiary)
                }
                .padding(8)
            }
        }
        .padding(6)
        .frame(width: 240)
        .task {
            // 每次打开都重读：电脑上刚装好 / 登录的引擎要能马上出现
            engines = (try? await session.engines()) ?? []
        }
    }
}

/// 换引擎后新对话底部的提示条：说明下一条消息会带上之前的上下文，可回到原对话或不带上下文。
struct ChatHandoffBanner: View {
    let handoff: PendingHandoff
    let onBack: () -> Void
    let onDismiss: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: "arrow.left.arrow.right").foregroundStyle(CT.accent)
            Text(Self.message(handoff))
                .foregroundStyle(CT.textSecondary)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button("回到原对话", action: onBack)
                .font(CT.font(CT.small, .medium))
                .buttonStyle(.plain)
                .foregroundStyle(CT.accent)
            Button(action: onDismiss) {
                Image(systemName: "xmark").font(.system(size: 10, weight: .semibold))
            }
            .buttonStyle(.plain)
            .foregroundStyle(CT.textTertiary)
            .accessibilityLabel(handoff.context == nil ? "关闭提示" : "不带上下文")
        }
        .font(CT.font(CT.small))
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(CT.accent.opacity(0.08), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .accessibilityElement(children: .contain)
    }

    static func message(_ handoff: PendingHandoff) -> String {
        let switched = "已从 \(handoff.fromLabel) 切换到 \(handoff.toLabel)"
        return handoff.context == nil ? switched : switched + "，下一条消息会带上之前对话的上下文"
    }
}
