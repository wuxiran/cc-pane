import SwiftUI

/// 终端会话的对话视图：按本机屏幕排版的气泡 + 工具卡，底部是等待确认卡与输入框。
struct SessionConversationView: View {
    let model: SessionConversationModel
    @State private var draft = ""
    @State private var sending = false
    @FocusState private var composerFocused: Bool

    var body: some View {
        transcript
            .safeAreaInset(edge: .bottom, spacing: 0) { bottomBar }
            .alert("操作失败", isPresented: errorBinding) {
                Button("好") { model.actionError = nil }
            } message: {
                Text(model.actionError ?? "")
            }
    }

    private var transcript: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 14) {
                    if model.hasEarlier {
                        Button {
                            Task { await model.loadEarlier() }
                        } label: {
                            if model.loadingEarlier { ProgressView() } else { Text("加载更早的消息") }
                        }
                        .font(.footnote)
                        .frame(maxWidth: .infinity)
                    }
                    if model.items.isEmpty && model.pendingSends.isEmpty { emptyState }
                    ForEach(ChatRowGroup.build(model.items)) { group in
                        ChatGroupView(group: group, terminals: [:]).id(group.id)
                    }
                    ForEach(Array(model.pendingSends.enumerated()), id: \.offset) { _, text in
                        UserBubble(text: text, pending: true)
                    }
                    if model.isBusy { GeneratingIndicator() }
                    Color.clear.frame(height: 1).id(Self.bottomId)
                }
                .chatColumn(gutter: DK.gutter)
                .padding(.vertical, 12)
            }
            .background(DK.canvas)
            .defaultScrollAnchor(.bottom)
            .scrollDismissesKeyboard(.interactively)
            .onChange(of: model.items.last?.id) { _, _ in proxy.scrollTo(Self.bottomId, anchor: .bottom) }
            .onChange(of: model.pendingSends.count) { _, _ in proxy.scrollTo(Self.bottomId, anchor: .bottom) }
            .onChange(of: model.prompt) { _, prompt in
                if prompt != nil { withAnimation { proxy.scrollTo(Self.bottomId, anchor: .bottom) } }
            }
        }
    }

    private static let bottomId = "conversation-bottom"

    @ViewBuilder private var emptyState: some View {
        if let notice = model.notice {
            ContentUnavailableView("暂无对话", systemImage: "bubble.left.and.text.bubble.right",
                                   description: Text(notice))
        } else {
            ProgressView("正在读取对话…").frame(maxWidth: .infinity).padding(.top, 80)
        }
    }

    private var bottomBar: some View {
        VStack(spacing: 8) {
            if model.isWaitingInput {
                PromptCard(prompt: model.prompt, enabled: model.canWrite) { key in
                    Task { await model.press(key) }
                }
                .padding(.horizontal, 12)
                .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            composer
        }
        // 与正文列同宽对齐（子视图各自带 12pt 边距）
        .frame(maxWidth: ChatColumn.maxWidth + 24)
        .frame(maxWidth: .infinity)
        .padding(.top, 6)
        .background(DK.canvas)
        .animation(.snappy, value: model.isWaitingInput)
    }

    private var composer: some View {
        HStack(alignment: .bottom, spacing: 8) {
            TextField(model.canWrite ? "发送到终端会话…" : "只读模式：电脑端未允许远程写入", text: $draft, axis: .vertical)
                .lineLimit(1...6)
                .focused($composerFocused)
                .padding(.horizontal, 14)
                .padding(.vertical, 9)
                .background(DK.card, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
                .disabled(!model.canWrite || model.isExited)
            Button {
                let text = draft
                sending = true
                Task {
                    if await model.submit(text) { draft = "" }
                    sending = false
                }
            } label: {
                Image(systemName: "arrow.up.circle.fill").font(.system(size: 32))
            }
            .disabled(!canSend)
            .accessibilityLabel("发送")
        }
        .padding(.horizontal, 12)
        .padding(.bottom, 8)
    }

    private var canSend: Bool {
        model.canWrite && !sending && !model.isExited
            && !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private var errorBinding: Binding<Bool> {
        Binding(get: { model.actionError != nil }, set: { if !$0 { model.actionError = nil } })
    }
}

/// 等待确认卡：有解析出的编号选项就逐个给按钮（写数字键），否则给通用按钮。
struct PromptCard: View {
    let prompt: PendingPromptDTO?
    let enabled: Bool
    let press: (String) -> Void

    static let escape = "\u{1B}"

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("等待你确认", systemImage: "hand.raised.fill")
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.orange)
            if let text = prompt?.text, !text.isEmpty {
                Text(text)
                    .font(.system(.footnote, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .lineLimit(8)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            let options = prompt?.options ?? []
            if options.isEmpty {
                HStack(spacing: 8) {
                    action("允许", key: "1", prominent: true)
                    action("拒绝", key: Self.escape)
                    action("回车", key: "\r")
                }
            } else {
                ForEach(options, id: \.self) { option in
                    action("\(option.key). \(option.label)", key: option.key, prominent: option.key == "1")
                }
                action("Esc 取消", key: Self.escape)
            }
            if !enabled {
                Text("只读模式：无法在此确认").font(.caption2).foregroundStyle(.secondary)
            }
        }
        .padding(12)
        .background(DK.card, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Color.orange.opacity(0.5))
        }
    }

    @ViewBuilder private func action(_ title: String, key: String, prominent: Bool = false) -> some View {
        let button = Button {
            press(key)
        } label: {
            Text(title)
                .font(.subheadline)
                .lineLimit(2)
                .multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .disabled(!enabled)
        if prominent { button.buttonStyle(.borderedProminent) } else { button.buttonStyle(.bordered) }
    }
}
