import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

/// 输入区：圆角输入卡（附件托盘 + 多行输入 + 发送 / 停止），下方一排：附件入口 + 配置胶囊（模式 / 模型 / 其它 select 配置）。
/// 附件 = 截图 / 照片：PhotosPicker（「最近截图」置顶）、粘贴剪贴板图片、iPad 拖放进输入卡；发送前按 1.8MB 预算压缩。
struct ChatComposer: View {
    let session: AcpChatSession
    @Binding var draft: String
    @FocusState private var focused: Bool
    @State private var attachments: [ComposerAttachment] = []
    @State private var pickerFilter: PHPickerFilter?
    @State private var pickerItems: [PhotosPickerItem] = []
    /// 压缩附件中（输入框与附件入口禁用，避免压缩期间的编辑被发送后清空误删）。
    @State private var encoding = false
    /// 压缩 + POST 整段：防重复发送。
    @State private var submitting = false
    @State private var alert: ComposerAlert?
    @State private var dropTargeted = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if session.readOnly {
                Label("远程只读：可查看对话，不能发送或审批", systemImage: "lock")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 4)
            }
            VStack(alignment: .leading, spacing: 6) {
                if !attachments.isEmpty {
                    ComposerAttachmentTray(attachments: attachments, removable: !encoding) { id in
                        withAnimation(.snappy) { attachments.removeAll { $0.id == id } }
                    }
                }
                TextField(placeholder, text: $draft, axis: .vertical)
                    .font(.callout)
                    .lineLimit(1...6)
                    .focused($focused)
                    .disabled(session.readOnly || encoding)
                    .padding(.horizontal, 4)
                    .padding(.top, 4)
                HStack(alignment: .center, spacing: 6) {
                    attachMenu
                    chips
                    Spacer(minLength: 0)
                    actionButton
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .background(DK.card, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 22, style: .continuous)
                    .strokeBorder(dropTargeted ? Color.accentColor : focused ? Color.accentColor.opacity(0.5) : Color.primary.opacity(0.08),
                                  lineWidth: dropTargeted ? 2 : 1)
            }
            // iPad：从其他 App / 截图缩略图拖进来
            .onDrop(of: [.image], isTargeted: $dropTargeted) { providers in
                guard availability.isAvailable, !encoding else {
                    if let reason = availability.reason { alert = .attach(reason) }
                    return false
                }
                loadDropped(providers)
                return true
            }
        }
        // 与消息列同一条边距线（ChatScreen 的 chatColumn(gutter: DK.gutter)）
        .padding(.horizontal, DK.gutter)
        .padding(.bottom, 8)
        .photosPicker(isPresented: pickerPresented, selection: $pickerItems,
                      maxSelectionCount: max(1, remainingSlots),
                      matching: pickerFilter ?? .images, preferredItemEncoding: .compatible)
        #if DEBUG
        .task { await debugSampleAttachments() }
        #endif
        .onChange(of: pickerItems) { _, items in
            guard !items.isEmpty else { return }
            pickerItems = []
            Task { await loadPicked(items) }
        }
        .alert(alert?.title ?? "", isPresented: Binding(get: { alert != nil }, set: { if !$0 { alert = nil } })) {
            Button("好") {}
        } message: {
            Text(alert?.message ?? "")
        }
    }

    #if DEBUG
    /// 截图验证：`-composerSampleImages N` 预填 N 张样例截图；`-composerAutoSend <文字>` 会话可发送后连图带字发出。
    private func debugSampleAttachments() async {
        let defaults = UserDefaults.standard
        let count = defaults.integer(forKey: "composerSampleImages")
        guard count > 0, attachments.isEmpty else { return }
        let samples = (0..<min(count, ChatAttachmentAvailability.maxImages)).compactMap { i in
            ComposerAttachment.make(image: Self.sampleScreenshot(i))
        }
        append(samples)
        guard let text = defaults.string(forKey: "composerAutoSend") else { return }
        for _ in 0..<40 where !(session.canSend && availability.isAvailable) {
            try? await Task.sleep(for: .milliseconds(250))
        }
        draft = text
        submit()
    }

    private static func sampleScreenshot(_ index: Int) -> UIImage {
        let size = CGSize(width: 1179, height: 2556)
        let colors: [UIColor] = [.systemIndigo, .systemTeal, .systemOrange, .systemPink]
        return UIGraphicsImageRenderer(size: size).image { ctx in
            colors[index % colors.count].setFill()
            ctx.fill(CGRect(origin: .zero, size: size))
            UIColor.white.withAlphaComponent(0.9).setFill()
            ctx.fill(CGRect(x: 60, y: 300, width: size.width - 120, height: 900))
            let text = "截图 \(index + 1)\nError: Cannot find 'OutputSequencer' in scope" as NSString
            text.draw(in: CGRect(x: 100, y: 360, width: size.width - 200, height: 800),
                      withAttributes: [.font: UIFont.systemFont(ofSize: 64, weight: .semibold), .foregroundColor: UIColor.black])
        }
    }
    #endif

    // MARK: - 附件

    private var availability: ChatAttachmentAvailability {
        session.attachmentAvailability(engineLabel: AcpEngineStyle.label(session.state.snapshot?.engineId ?? "引擎"))
    }

    private var remainingSlots: Int { ChatAttachmentAvailability.maxImages - attachments.count }

    private var pickerPresented: Binding<Bool> {
        Binding(get: { pickerFilter != nil }, set: { if !$0 { pickerFilter = nil } })
    }

    /// 附件入口：不可用时整体置灰，菜单里只给出原因（引擎不支持图片 / 只读 / 未就绪）。
    private var attachMenu: some View {
        let availability = self.availability
        let full = remainingSlots <= 0
        return Menu {
            if let reason = availability.reason {
                Text(reason)
            } else if full {
                Text("一条消息最多附 \(ChatAttachmentAvailability.maxImages) 张图片")
            } else {
                Button("最近截图", systemImage: "camera.viewfinder") { pickerFilter = .screenshots }
                Button("照片图库", systemImage: "photo.on.rectangle") { pickerFilter = .images }
                Button("粘贴图片", systemImage: "doc.on.clipboard") { pasteImages() }
                    .disabled(!UIPasteboard.general.hasImages)
            }
        } label: {
            Image(systemName: availability.isAvailable ? "photo.badge.plus" : "photo.badge.exclamationmark")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(availability.isAvailable && !full ? Color.accentColor : Color.secondary)
                .frame(width: 30, height: 30)
                .background(DK.inset, in: Circle())
                .opacity(availability.isAvailable ? 1 : 0.55)
        }
        .disabled(encoding) // 压缩中：新加的图不会进这一条，也不该被发送成功后的清理误删
        .accessibilityLabel(availability.isAvailable ? "添加图片" : "添加图片（不可用）")
        .accessibilityHint(availability.reason ?? "最近截图、照片图库或粘贴")
        .accessibilityIdentifier("composer-attach")
    }

    private func append(_ items: [ComposerAttachment]) {
        let room = max(0, remainingSlots)
        if items.count > room {
            alert = .attach("一条消息最多附 \(ChatAttachmentAvailability.maxImages) 张图片，多出的 \(items.count - room) 张未添加")
        }
        withAnimation(.snappy) { attachments += items.prefix(room) }
    }

    private func loadPicked(_ items: [PhotosPickerItem]) async {
        var loaded: [ComposerAttachment] = []
        var failed = 0
        for item in items {
            if let data = try? await item.loadTransferable(type: Data.self), let attachment = await ComposerAttachment.make(data: data) {
                loaded.append(attachment)
            } else {
                failed += 1
            }
        }
        append(loaded)
        if failed > 0 { alert = .attach("有 \(failed) 张图片读取失败（可能还在从 iCloud 下载）") }
    }

    private func pasteImages() {
        let images = UIPasteboard.general.images ?? []
        let made = images.compactMap { ComposerAttachment.make(image: $0) }
        if made.isEmpty { alert = .attach("剪贴板里没有可用的图片") } else { append(made) }
    }

    private func loadDropped(_ providers: [NSItemProvider]) {
        for provider in providers where provider.hasItemConformingToTypeIdentifier(UTType.image.identifier) {
            _ = provider.loadDataRepresentation(forTypeIdentifier: UTType.image.identifier) { data, _ in
                Task { @MainActor in
                    if let data, let attachment = await ComposerAttachment.make(data: data) {
                        append([attachment])
                    } else {
                        alert = .attach("拖入的图片无法读取")
                    }
                }
            }
        }
    }

    /// 发送：有附件时先在后台按预算压缩（期间输入框 / 附件入口禁用）；压不下去明确提示。
    /// 只有服务端接受（`.sent`）才清空——且只清发出去的那段文字和那几张图，期间新加的不动；
    /// 不满足发送条件 / POST 失败都保留草稿与附件并提示原因。
    private func submit() {
        guard !submitting else { return }
        let text = draft
        let sent = attachments
        if let reason = session.sendBlockedReason {
            alert = .send(reason)
            return
        }
        if !sent.isEmpty, let reason = availability.reason {
            alert = .attach(reason)
            return
        }
        submitting = true
        Task {
            defer {
                submitting = false
                encoding = false
            }
            var encoded: [PromptImage] = []
            if !sent.isEmpty {
                encoding = true
                let images = sent.map(\.image)
                do {
                    encoded = try await Task.detached(priority: .userInitiated) {
                        try ImageAttachmentEncoder.fit(images, text: text.trimmingCharacters(in: .whitespacesAndNewlines))
                    }.value
                } catch {
                    alert = .attach(error.localizedDescription)
                    return
                }
                encoding = false
            }
            switch await session.send(text, images: encoded) {
            case .sent:
                draft = ComposerClearing.draft(current: draft, sent: text)
                attachments = ComposerClearing.remaining(attachments, sentIds: Set(sent.map(\.id)))
            case .blocked(let reason):
                alert = .send(reason)
            case .failed(let reason):
                alert = .sendFailed(reason)
            }
        }
    }

    private var placeholder: String {
        switch session.state.phase {
        case .starting: "agent 启动中…"
        case .exited, .failed: "会话已结束"
        default: "给 agent 发消息"
        }
    }

    @ViewBuilder private var actionButton: some View {
        if session.isGenerating {
            Button {
                Task { await session.cancelTurn() }
            } label: {
                Image(systemName: "stop.fill")
                    .font(.system(size: 13, weight: .bold))
                    .foregroundStyle(.white)
                    .frame(width: 32, height: 32)
                    .background(Color.red, in: Circle())
            }
            .disabled(session.readOnly)
            .accessibilityLabel("停止本轮")
        } else {
            let hasContent = !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !attachments.isEmpty
            let enabled = session.canSend && hasContent && !submitting
            Button {
                submit()
            } label: {
                Group {
                    if submitting {
                        ProgressView().controlSize(.small).tint(.white)
                    } else {
                        Image(systemName: "arrow.up").font(.system(size: 15, weight: .bold))
                    }
                }
                .foregroundStyle(enabled ? Color.white : Color.secondary)
                .frame(width: 32, height: 32)
                .background(enabled || submitting ? Color.accentColor : DK.inset, in: Circle())
            }
            .disabled(!enabled)
            .accessibilityLabel("发送")
        }
    }

    /// 模式 / 模型 / 配置项各一个胶囊菜单；横向可滚，避免窄屏溢出。
    @ViewBuilder private var chips: some View {
        let snapshot = session.state.snapshot
        let modes = snapshot?.modes ?? []
        let models = snapshot?.models ?? []
        let configs = snapshot?.configOptions ?? []
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                if !modes.isEmpty {
                    chip(symbol: "dial.medium", choices: modes, current: snapshot?.currentModeId, title: "模式") { id in
                        Task { await session.setMode(id) }
                    }
                }
                if !models.isEmpty {
                    chip(symbol: "cpu", choices: models, current: snapshot?.currentModelId, title: "模型") { id in
                        Task { await session.setModel(id) }
                    }
                }
                ForEach(configs) { option in
                    chip(symbol: "slider.horizontal.3", choices: option.choices, current: option.currentValue,
                         title: option.name) { value in
                        Task { await session.setConfigOption(option.configId, value: value) }
                    }
                }
            }
        }
        // 不能 scrollClipDisabled：配置项多时（claude 4 个）胶囊会画到发送按钮下面、溢出输入卡。
        .mask(LinearGradient(stops: [.init(color: .black, location: 0.9), .init(color: .clear, location: 1)],
                             startPoint: .leading, endPoint: .trailing))
        .disabled(session.readOnly || session.state.phase.isTerminal)
    }

    private func chip(symbol: String, choices: [AcpChoice], current: String?, title: String,
                      apply: @escaping (String) -> Void) -> some View {
        Menu {
            Picker(title, selection: Binding(get: { current ?? "" }, set: { if $0 != current { apply($0) } })) {
                ForEach(choices) { Text($0.name).tag($0.id) }
            }
        } label: {
            HStack(spacing: 4) {
                Image(systemName: symbol).imageScale(.small)
                Text(choices.first { $0.id == current }?.name ?? title).lineLimit(1)
                    .frame(maxWidth: 120)
                Image(systemName: "chevron.down").font(.system(size: 8, weight: .bold))
            }
            .font(.caption.weight(.medium))
            .foregroundStyle(.secondary)
            .padding(.horizontal, 9)
            .padding(.vertical, 6)
            .background(DK.inset, in: Capsule())
        }
        .tint(.primary)
        .accessibilityLabel("\(title)：\(choices.first { $0.id == current }?.name ?? "未选择")")
    }
}

/// 输入区的提示框：附件问题 / 发不出去 / 发送失败。
struct ComposerAlert: Equatable {
    var title: String
    var message: String

    static func attach(_ message: String) -> ComposerAlert { ComposerAlert(title: "无法添加图片", message: message) }
    static func send(_ message: String) -> ComposerAlert { ComposerAlert(title: "暂时无法发送", message: message) }
    static func sendFailed(_ message: String) -> ComposerAlert {
        ComposerAlert(title: "发送失败", message: "\(message)\n\n内容和图片仍保留在输入框，可以重新发送。")
    }
}

/// 发送成功后的清理：只清掉已发出的那段文字和那几张图（发送期间用户新输入 / 新加的保留）。
enum ComposerClearing {
    static func draft(current: String, sent: String) -> String { current == sent ? "" : current }

    static func remaining<T: Identifiable>(_ current: [T], sentIds: Set<T.ID>) -> [T] {
        current.filter { !sentIds.contains($0.id) }
    }
}
