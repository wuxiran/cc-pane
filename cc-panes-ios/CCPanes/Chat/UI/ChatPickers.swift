import SwiftUI

/// 输入区底栏的紧凑选择器（对齐桌面 HeaderSelect / ChatModelPicker / ChatAddMenu 的下拉）：
/// 触发器 = 28pt 高的 ghost 小按钮（图标 + 当前值 + ⌄）；弹出 = 浮层底的小 popover 列表（名称 + 说明 + ✓），
/// iPhone 上也保持 popover（不变成整屏 sheet / 系统大菜单）。

typealias ChatPickerApply = (ChatPickerGroup.Target, String) -> Void

// MARK: - 触发器

/// 底栏 ghost 小按钮的外观（桌面 `h-7 rounded-md px-2 text-xs text-secondary`）。
struct ChatChipLabel: View {
    var symbol: String?
    var text: String?
    var chevron = true
    var active = false

    var body: some View {
        HStack(spacing: 4) {
            if let symbol {
                Image(systemName: symbol).font(.system(size: 12, weight: .medium)).opacity(0.8)
            }
            if let text {
                Text(text).font(CT.font(CT.small)).lineLimit(1).fixedSize()
            }
            if chevron {
                Image(systemName: "chevron.down").font(.system(size: 8, weight: .semibold)).opacity(0.7)
            }
        }
        .foregroundStyle(active ? CT.textPrimary : CT.textSecondary)
        .padding(.horizontal, 8)
        .frame(height: 30)
        .background(active ? CT.hover : .clear, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
        .contentShape(Rectangle())
    }
}

/// 圆形 ghost 图标按钮（「+」/「⋯」：桌面 `h-8 w-8 rounded-full`）。
struct ChatCircleIcon: View {
    let symbol: String
    var active = false
    var dim = false

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 15, weight: .regular))
            .foregroundStyle(active ? CT.textPrimary : CT.textSecondary)
            .frame(width: 32, height: 32)
            .background(active ? CT.hover : .clear, in: Circle())
            .opacity(dim ? 0.5 : 1)
            .contentShape(Circle())
    }
}

// MARK: - 浮层列表

/// popover 里的一行：名称 13 + 说明 11（tertiary）+ 右侧 ✓。
struct ChatPopoverRow: View {
    var symbol: String?
    let title: String
    var detail: String?
    var checked = false
    var tint: Color?
    var disabled = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(alignment: .top, spacing: 10) {
                if let symbol {
                    Image(systemName: symbol)
                        .font(.system(size: 14))
                        .foregroundStyle(tint ?? CT.textSecondary)
                        .frame(width: 18)
                        .padding(.top, 1)
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(CT.font(CT.row)).foregroundStyle(tint ?? CT.textPrimary)
                    if let detail, !detail.isEmpty {
                        Text(detail).font(CT.font(CT.caption)).foregroundStyle(CT.textTertiary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 8)
                if checked {
                    Image(systemName: "checkmark").font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(CT.textSecondary).padding(.top, 2)
                        .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 7)
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(ChatRowButtonStyle())
        .disabled(disabled)
        .opacity(disabled ? 0.5 : 1)
        .accessibilityAddTraits(checked ? .isSelected : [])
    }
}

/// 列表行按压态 = hover 底（圆角 8）。
struct ChatRowButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(configuration.isPressed ? CT.hover : .clear, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }
}

/// 分组标题（桌面 DropdownMenuLabel：12px tertiary）。
struct ChatPopoverHeader: View {
    let title: String

    var body: some View {
        Text(title)
            .font(CT.font(CT.small))
            .foregroundStyle(CT.textTertiary)
            .padding(.horizontal, 8)
            .padding(.top, 6)
            .padding(.bottom, 2)
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// 一个分组的全部选项。
struct ChatGroupRows: View {
    let group: ChatPickerGroup
    var showHeader = true
    var disabled = false
    let pick: (String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if showHeader { ChatPopoverHeader(title: group.title) }
            ForEach(group.choices) { choice in
                ChatPopoverRow(title: choice.name, detail: choice.description, checked: choice.id == group.current,
                               disabled: disabled) { pick(choice.id) }
            }
        }
    }
}

/// 按内容估一个 popover 高度（ScrollView 在 popover 里没有固有高度）。
enum ChatPopoverSizing {
    static let maxHeight: CGFloat = 420

    static func height(groups: [ChatPickerGroup], extraRows: Int = 0, headers: Int? = nil) -> CGFloat {
        let rows = groups.flatMap(\.choices).reduce(CGFloat(0)) { $0 + ($1.description == nil ? 32 : 50) }
        let headerCount = CGFloat(headers ?? groups.count)
        return min(maxHeight, rows + CGFloat(extraRows) * 32 + headerCount * 26 + 12)
    }
}

extension View {
    /// 浮层外观：overlay 底、圆角 12；iPhone 上也保持 popover。
    func chatPopover<Content: View>(isPresented: Binding<Bool>, @ViewBuilder content: @escaping () -> Content) -> some View {
        popover(isPresented: isPresented, arrowEdge: .bottom) {
            content()
                .presentationCompactAdaptation(.popover)
                .presentationBackground(CT.overlay)
        }
    }
}

// MARK: - 选择器

/// 单个配置项下拉（桌面 HeaderSelect）。
struct ChatSelectButton: View {
    let group: ChatPickerGroup
    var disabled = false
    let apply: ChatPickerApply
    @State private var open = false

    var body: some View {
        Button { open = true } label: {
            ChatChipLabel(symbol: group.symbol, text: group.currentName ?? group.title, active: open)
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .accessibilityLabel("\(group.title)：\(group.currentName ?? "未选择")")
        .chatPopover(isPresented: $open) {
            ScrollView {
                ChatGroupRows(group: group, disabled: disabled) { value in
                    open = false
                    if value != group.current { apply(group.target, value) }
                }
                .padding(6)
            }
            .frame(width: 260, height: ChatPopoverSizing.height(groups: [group]))
        }
    }
}

/// 合并模型选择器（桌面 ChatModelPicker）：触发器 = 引擎图标 + 「模型 · 档位 · 权限模式」；
/// 弹出 = 「模型」列表 + 右列「推理」档位（窄屏改为上下排）+ 底部「权限模式」；只有一类时只显示那一节。
struct ChatModelButton: View {
    let engineId: String
    let controls: ChatSessionControls
    var disabled = false
    let apply: ChatPickerApply
    @Environment(\.chatMetrics) private var metrics
    @State private var open = false

    var body: some View {
        Button { open = true } label: {
            ChatChipLabel(symbol: AcpEngineStyle.symbol(engineId), text: controls.pickerLabel ?? AcpEngineStyle.label(engineId),
                          active: open)
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .accessibilityLabel("模型与权限模式：\(controls.pickerLabel ?? "默认")")
        .accessibilityIdentifier("chat-model-picker")
        .chatPopover(isPresented: $open) { popover }
        #if DEBUG
        .task { if await ChatDebugPicker.wait("model") { open = true } }
        #endif
    }

    private var popover: some View {
        let columns = !metrics.narrow && controls.effort != nil && controls.model != nil
        let height = columns
            ? ChatPopoverSizing.height(groups: [controls.model].compactMap { $0 }, headers: 1)
            : ChatPopoverSizing.height(groups: [controls.model, controls.effort].compactMap { $0 })
        let hasTop = controls.model != nil || controls.effort != nil
        return VStack(spacing: 0) {
            if !hasTop {
                EmptyView()
            } else if columns {
                HStack(alignment: .top, spacing: 0) {
                    ScrollView { modelRows.padding(6) }
                    Rectangle().fill(CT.border).frame(width: 1)
                    ScrollView { effortRows.padding(6) }.frame(width: 150)
                }
                .frame(height: max(height, ChatPopoverSizing.height(groups: [controls.effort].compactMap { $0 })))
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 4) {
                        modelRows
                        effortRows
                    }
                    .padding(6)
                }
                .frame(height: height)
            }
            if let mode = controls.mode {
                // 桌面把模式放在选择器底部（footer）；这里直接列出，免得 popover 里再套 popover
                if hasTop { Rectangle().fill(CT.border).frame(height: 1) }
                ChatGroupRows(group: mode, disabled: disabled) { pick(mode, $0) }
                    .padding(6)
            }
        }
        .frame(width: columns ? 420 : 280)
    }

    @ViewBuilder private var modelRows: some View {
        if let model = controls.model {
            ChatGroupRows(group: model, disabled: disabled) { pick(model, $0) }
        }
    }

    @ViewBuilder private var effortRows: some View {
        if let effort = controls.effort {
            ChatGroupRows(group: ChatPickerGroup(target: effort.target, title: "推理", symbol: effort.symbol,
                                                 current: effort.current, choices: effort.choices),
                          disabled: disabled) { pick(effort, $0) }
        }
    }

    private func pick(_ group: ChatPickerGroup, _ value: String) {
        open = false
        if value != group.current { apply(group.target, value) }
    }
}

/// 「⋯」：底栏放不下的控件收在这里（每个分组一段）。
struct ChatOverflowButton: View {
    let groups: [ChatPickerGroup]
    var disabled = false
    let apply: ChatPickerApply
    @State private var open = false

    var body: some View {
        Button { open = true } label: {
            ChatCircleIcon(symbol: "ellipsis", active: open)
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .accessibilityLabel("更多会话选项")
        .accessibilityIdentifier("chat-controls-overflow")
        #if DEBUG
        .task { if await ChatDebugPicker.wait("overflow") { open = true } }
        #endif
        .chatPopover(isPresented: $open) {
            ScrollView {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(Array(groups.enumerated()), id: \.element.id) { index, group in
                        if index > 0 { Rectangle().fill(CT.border).frame(height: 1).padding(.vertical, 2) }
                        ChatGroupRows(group: group, disabled: disabled) { value in
                            open = false
                            if value != group.current { apply(group.target, value) }
                        }
                    }
                }
                .padding(6)
            }
            .frame(width: 280, height: ChatPopoverSizing.height(groups: groups))
        }
    }
}

/// 上下文用量环（桌面 ContextUsageRing）：18pt 环 + 百分比；≥70% 警示、≥90% 危险。
struct ChatUsageRing: View {
    let usage: AcpUsage

    private var tone: Color {
        usage.fraction >= 0.9 ? CT.danger : usage.fraction >= 0.7 ? CT.warning : CT.accent
    }

    var body: some View {
        HStack(spacing: 5) {
            ZStack {
                Circle().stroke(tone.opacity(0.2), lineWidth: 2)
                Circle().trim(from: 0, to: usage.fraction)
                    .stroke(tone, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                    .rotationEffect(.degrees(-90))
            }
            .frame(width: 14, height: 14)
            Text("\(Int((usage.fraction * 100).rounded()))%")
                .font(CT.font(CT.caption).monospacedDigit())
        }
        .foregroundStyle(tone)
        .padding(.horizontal, 4)
        .frame(height: 28)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("上下文已用 \(Int(usage.fraction * 100))%")
    }
}

#if DEBUG
/// 截图用：`-chatOpenPicker model|add|overflow` 对话出现 2 秒后自动展开对应弹层。
enum ChatDebugPicker {
    static func wait(_ name: String) async -> Bool {
        guard UserDefaults.standard.string(forKey: "chatOpenPicker") == name else { return false }
        try? await Task.sleep(for: .seconds(2))
        return !Task.isCancelled
    }
}
#endif
