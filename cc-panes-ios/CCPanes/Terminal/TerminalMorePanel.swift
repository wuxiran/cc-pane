import SwiftUI
import UIKit

/// 终端按键的统一触感（阅读排版按键栏 / 「更多」面板）。
@MainActor
enum TerminalKeyFeedback {
    private static let generator = UIImpactFeedbackGenerator(style: .light)

    static func tap() {
        generator.impactOccurred()
    }
}

/// 「更多」面板：分组按键网格。点键直接发（面板不关，可以连按）；点修饰键锁定后关闭面板，回键盘敲字母。
/// 长按（或右上角「编辑」后点按）把键固定到主按键栏。
struct TerminalMorePanel: View {
    let cliTool: String?
    /// 当前锁定的粘滞修饰键（高亮）。
    let armed: StickyModifier?
    let onKey: (ExtraKey) -> Void
    /// 原始终端模式才有：触摸手势是否上报给程序（鼠标模式）。
    var touchReporting: Binding<Bool>? = nil
    /// 面板关掉时（原始终端：刷新固定键、键盘回来）。
    var onClose: (() -> Void)? = nil
    @Environment(\.dismiss) private var dismiss
    @State private var pins = TerminalKeyPins.shared
    @State private var editing = false
    @State private var pinFull = false

    private let columns = [GridItem(.adaptive(minimum: 68, maximum: 120), spacing: 8)]

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    if !pins.keys.isEmpty || editing {
                        Text(editing ? "点按键固定到按键栏 / 取消固定（最多 \(TerminalKeyPins.limit) 个）"
                                     : "已固定 \(pins.ids.count) 个到按键栏 · 长按可取消")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }
                    ForEach(ExtraKeyCatalog.groups(cliTool: cliTool)) { group in
                        VStack(alignment: .leading, spacing: 8) {
                            Text(group.title).font(.subheadline.weight(.semibold)).foregroundStyle(.secondary)
                            LazyVGrid(columns: columns, spacing: 8) {
                                ForEach(group.keys) { key in keyButton(key) }
                            }
                        }
                    }
                    if let touchReporting {
                        Toggle(isOn: touchReporting) {
                            Label("触摸手势上报给程序（鼠标模式）", systemImage: "hand.draw")
                        }
                        .padding(.top, 4)
                    }
                }
                .padding(16)
            }
            .navigationTitle("更多按键")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button(editing ? "完成编辑" : "编辑") { editing.toggle() }
                        .accessibilityIdentifier("more-keys-edit")
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button("完成") { dismiss() }
                }
            }
            .alert("按键栏已满", isPresented: $pinFull) {
                Button("好", role: .cancel) {}
            } message: {
                Text("最多固定 \(TerminalKeyPins.limit) 个键，先取消几个再固定。")
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .onDisappear { onClose?() }
    }

    private func keyButton(_ key: ExtraKey) -> some View {
        let pinned = pins.contains(key.id)
        let isArmed: Bool = {
            if case .modifier(let m) = key.action { return m == armed }
            return false
        }()
        return Button {
            TerminalKeyFeedback.tap()
            if editing {
                togglePin(key)
            } else {
                onKey(key)
                if case .modifier = key.action { dismiss() }
            }
        } label: {
            VStack(spacing: 2) {
                Text(key.label)
                    .font(.system(size: 16, weight: .semibold))
                    .lineLimit(1)
                    .minimumScaleFactor(0.6)
                if !key.hint.isEmpty {
                    Text(key.hint)
                        .font(.system(size: 10))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .minimumScaleFactor(0.7)
                }
            }
            .frame(maxWidth: .infinity, minHeight: 48)
            .padding(.horizontal, 4)
            .background(isArmed ? Color.accentColor.opacity(0.35) : Color(.secondarySystemFill),
                        in: RoundedRectangle(cornerRadius: 10))
            .overlay(alignment: .topTrailing) {
                if pinned || editing {
                    Image(systemName: pinned ? "pin.fill" : "pin")
                        .font(.system(size: 9, weight: .bold))
                        .foregroundStyle(pinned ? Color.accentColor : Color.secondary)
                        .padding(4)
                }
            }
        }
        .buttonStyle(.plain)
        .accessibilityLabel(key.hint.isEmpty ? key.label : "\(key.label)，\(key.hint)")
        .accessibilityValue(pinned ? "已固定到按键栏" : "")
        .accessibilityIdentifier("more-key-\(key.id)")
        .contextMenu {
            Button(pinned ? "从按键栏取消固定" : "固定到按键栏", systemImage: pinned ? "pin.slash" : "pin") {
                togglePin(key)
            }
        }
    }

    private func togglePin(_ key: ExtraKey) {
        if !pins.toggle(key.id) { pinFull = true }
    }
}
