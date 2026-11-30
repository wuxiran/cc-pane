import SwiftUI

/// 停靠在输入框上方的审批卡（桌面 PermissionCard）：warning 10% 底 + 30% 描边、圆角 12；
/// 选项全部来自服务端 payload（optionId/name/kind）：allow → success 色、reject → danger 色、其余中性。
struct PermissionCard: View {
    let request: PendingPermission
    let queued: Int
    let readOnly: Bool
    let onRespond: (String?) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "checkmark.shield").font(.system(size: 14))
                Text("权限请求").font(CT.font(CT.small, .medium))
                if let meta {
                    Text(meta).font(CT.font(CT.caption)).foregroundStyle(CT.textTertiary)
                }
                Spacer(minLength: 0)
            }
            .foregroundStyle(CT.warning)
            Text(request.title)
                .font(CT.font(CT.small))
                .foregroundStyle(CT.textPrimary)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 4)
            if let detail = request.detail {
                Text(detail)
                    .font(CT.mono(CT.caption))
                    .foregroundStyle(CT.textSecondary)
                    .lineLimit(3)
                    .truncationMode(.middle)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
                    .background(CT.hover, in: RoundedRectangle(cornerRadius: 4, style: .continuous))
                    .padding(.top, 6)
            }
            if let error = request.error {
                Text(error).font(CT.font(CT.small)).foregroundStyle(CT.danger).padding(.top, 4)
            }
            options.padding(.top, 8)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(CT.statusBg(CT.warning), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .background(CT.content, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(CT.statusBorder(CT.warning)))
        .shadow(color: .black.opacity(0.06), radius: 2, y: 1)
    }

    private var meta: String? {
        let parts = [request.toolKind.map(AcpToolCall.kindLabel), queued > 0 ? "还有 \(queued) 项排队" : nil].compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    @ViewBuilder private var options: some View {
        if readOnly {
            Label("远程只读模式，请在电脑端处理", systemImage: "lock")
                .font(CT.font(CT.small)).foregroundStyle(CT.textTertiary)
        } else if request.options.isEmpty {
            Button { onRespond(nil) } label: { optionLabel("取消请求", tone: nil) }
                .buttonStyle(PressableCardStyle())
        } else {
            ChatFlowLayout(spacing: 8) {
                ForEach(request.options) { option in
                    Button {
                        onRespond(option.optionId)
                    } label: {
                        optionLabel(option.name, tone: tone(option))
                    }
                    .buttonStyle(PressableCardStyle())
                    .disabled(request.responding)
                }
            }
            .opacity(request.responding ? 0.5 : 1)
            .overlay(alignment: .leading) { if request.responding { ProgressView().controlSize(.small) } }
        }
    }

    private func optionLabel(_ title: String, tone: Color?) -> some View {
        Text(title)
            .font(CT.font(CT.small))
            .foregroundStyle(tone ?? CT.textPrimary)
            .lineLimit(1)
            .padding(.horizontal, 12)
            .frame(minHeight: 30)
            .background(tone.map(CT.statusBg) ?? Color.clear, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous)
                .strokeBorder(tone.map(CT.statusBorder) ?? CT.border))
    }

    private func tone(_ option: PermissionOption) -> Color? {
        if option.kind.hasPrefix("allow") { return CT.success }
        if option.kind.hasPrefix("reject") { return CT.danger }
        return nil
    }
}

/// 停靠的提问卡（桌面 QuestionCard：overlay 底、圆角 16；选项行带序号方块；「跳过」+「发送」胶囊）。
/// 看不懂的 schema 只给「跳过 / 取消」。
struct QuestionCardView: View {
    let request: PendingQuestion
    let readOnly: Bool
    let onRespond: (JSONValue) -> Void
    @State private var draft: [String: JSONValue] = [:]

    var body: some View {
        let content = request.form.content(from: draft)
        let sendDisabled = request.form.unsupported || content == nil
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "questionmark.circle").font(.system(size: 14))
                Text("Agent 提问").font(CT.font(CT.small, .medium))
                Spacer()
                Button { onRespond(.from(["action": "cancel"])) } label: {
                    Image(systemName: "xmark").font(.system(size: 12)).frame(width: 26, height: 26).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(request.responding || readOnly)
                .accessibilityLabel("关闭提问")
            }
            .foregroundStyle(CT.textSecondary)
            if !request.message.isEmpty {
                Text(request.message).font(CT.font(14)).foregroundStyle(CT.textPrimary).padding(.top, 10)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    ForEach(request.form.fields) { field in QuestionFieldView(field: field, value: binding(field.id)) }
                }
            }
            .frame(maxHeight: 280)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.top, 10)
            if request.form.unsupported {
                Text("部分问题\(BuildTarget.deviceNoun)端暂不支持，请到电脑端回答或跳过").font(CT.font(CT.small)).foregroundStyle(CT.warning)
                    .padding(.top, 8)
            }
            if let error = request.error {
                Text(error).font(CT.font(CT.small)).foregroundStyle(CT.danger).padding(.top, 8)
            }
            HStack(spacing: 8) {
                Spacer()
                Button { onRespond(.from(["action": "decline"])) } label: {
                    Text("跳过").font(CT.font(14)).foregroundStyle(CT.textPrimary)
                        .padding(.horizontal, 12).frame(minHeight: 32)
                        .overlay(Capsule().strokeBorder(CT.border))
                }
                .buttonStyle(PressableCardStyle())
                Button {
                    if let content { onRespond(.object(["action": .string("accept"), "content": .object(content)])) }
                } label: {
                    Text(request.responding ? "发送中…" : "发送").font(CT.font(14, .medium)).foregroundStyle(CT.content)
                        .padding(.horizontal, 16).frame(minHeight: 32)
                        .background(CT.accent, in: Capsule())
                        .opacity(sendDisabled ? 0.4 : 1)
                }
                .buttonStyle(PressableCardStyle())
                .disabled(sendDisabled)
            }
            .disabled(request.responding || readOnly)
            .padding(.top, 12)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .background(CT.overlay, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(CT.border))
        .shadow(color: .black.opacity(0.06), radius: 2, y: 1)
    }

    private func binding(_ id: String) -> Binding<JSONValue?> {
        Binding(get: { draft[id] }, set: { draft[id] = $0 })
    }
}

struct QuestionFieldView: View {
    let field: QuestionForm.Field
    @Binding var value: JSONValue?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Text(field.title).font(CT.font(14, .medium)).foregroundStyle(CT.textPrimary)
                if !field.required { Text("可选").font(CT.font(CT.small)).foregroundStyle(CT.textSecondary) }
            }
            if let description = field.description {
                Text(description).font(CT.font(CT.small)).foregroundStyle(CT.textSecondary)
            }
            control
        }
    }

    @ViewBuilder private var control: some View {
        if !field.choices.isEmpty {
            VStack(spacing: 4) {
                ForEach(Array(field.choices.enumerated()), id: \.element.value) { index, choice in
                    let selected = isSelected(choice.value)
                    Button { toggle(choice.value) } label: {
                        HStack(spacing: 12) {
                            Group {
                                if selected && field.type == .array {
                                    Image(systemName: "checkmark").font(.system(size: 12, weight: .semibold))
                                } else {
                                    Text("\(index + 1)").font(CT.font(CT.small))
                                }
                            }
                            .foregroundStyle(CT.textSecondary)
                            .frame(width: 28, height: 28)
                            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(CT.border))
                            Text(choice.title).font(CT.font(14)).foregroundStyle(CT.textPrimary)
                                .multilineTextAlignment(.leading)
                            Spacer(minLength: 0)
                            if selected {
                                Image(systemName: "arrow.right").font(.system(size: 13)).foregroundStyle(CT.textSecondary)
                            }
                        }
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .background(selected ? CT.activeBg : .clear, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(selected ? .isSelected : [])
                }
            }
        } else if field.type == .boolean {
            Toggle(field.title, isOn: Binding(get: { value?.bool ?? false }, set: { value = .bool($0) }))
                .labelsHidden()
                .tint(CT.accent)
        } else {
            TextField("", text: Binding(get: { value?.string ?? "" }, set: { value = .string($0) }),
                      prompt: Text("输入回答").foregroundStyle(CT.textTertiary))
                .font(CT.font(14))
                .foregroundStyle(CT.textPrimary)
                .keyboardType(field.type == .string ? .default : .decimalPad)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(CT.border))
        }
    }

    private func isSelected(_ choice: String) -> Bool {
        if let list = value?.array { return list.contains(.string(choice)) }
        return value?.string == choice
    }

    private func toggle(_ choice: String) {
        guard field.type == .array else { value = .string(choice); return }
        var list = value?.array ?? []
        if let i = list.firstIndex(of: .string(choice)) { list.remove(at: i) } else { list.append(.string(choice)) }
        value = .array(list)
    }
}
