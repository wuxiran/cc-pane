import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

/// 输入区（对齐桌面 ChatComposer）：圆角输入卡 = 附件托盘 + 多行输入 + 底部工具条
/// （左：「+」添加 / 合并模型选择器 / 其余配置项；右：上下文用量环 / 发送·停止）。
/// 工具条只占一行：放不下时把配置项、再把模型按钮折进「⋯」，不截断文字（`ChatToolbarFold`）。
/// 附件 = 截图 / 照片：「+」里的最近截图 / 照片图库 / 粘贴剪贴板图片、iPad 拖放进输入卡；发送前按 1.8MB 预算压缩。
/// 语音转录：发送键左侧麦克风，系统语音识别（优先本机），识别结果追加进草稿、不自动发送（`VoiceTranscriber`）。
struct ChatComposer: View {
    let session: AcpChatSession
    @Bindable var composer: ComposerText
    /// 附件草稿存在哪个会话名下（`ComposerDraftStore`）。
    let draftKey: String
    private var draft: String {
        get { composer.text }
        nonmutating set { composer.text = newValue }
    }
    @State private var restored = false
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
    @State private var addOpen = false
    @State private var voice = VoiceTranscriber()
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.chatMetrics) private var metrics

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if session.readOnly {
                Label("远程只读：可查看对话，不能发送或审批", systemImage: "lock")
                    .font(CT.font(CT.small))
                    .foregroundStyle(CT.textTertiary)
                    .padding(.horizontal, 4)
            }
            VStack(alignment: .leading, spacing: 0) {
                if voice.isActive {
                    voiceStatus
                        .padding(.bottom, metrics.narrow ? 8 : 10)
                }
                if !attachments.isEmpty {
                    ComposerAttachmentTray(attachments: attachments, removable: !encoding) { id in
                        withAnimation(.snappy) { attachments.removeAll { $0.id == id } }
                    }
                    .padding(.bottom, metrics.narrow ? 8 : 12)
                }
                TextField("", text: $composer.text, prompt: Text(placeholder).foregroundStyle(CT.textSecondary), axis: .vertical)
                    .font(CT.font(metrics.proseSize))
                    .foregroundStyle(CT.textPrimary)
                    .tint(CT.accent)
                    .lineLimit(2...8)
                    .lineSpacing(3)
                    .focused($focused)
                    .disabled(session.readOnly || encoding)
                    .frame(minHeight: metrics.composerMinInput, alignment: .topLeading)
                    .padding(.horizontal, 2)
                    .accessibilityLabel("消息")
                HStack(alignment: .center, spacing: metrics.narrow ? 4 : 6) {
                    addButton
                    controlsBar
                    Spacer(minLength: 0)
                    if let usage = session.state.usage { ChatUsageRing(usage: usage) }
                    micButton
                    actionButton
                }
                .padding(.top, metrics.narrow ? 8 : 12)
            }
            .padding(.horizontal, metrics.narrow ? 12 : 16)
            .padding(.top, metrics.narrow ? 14 : 16)
            .padding(.bottom, metrics.narrow ? 10 : 12)
            .background(CT.inputBg, in: RoundedRectangle(cornerRadius: metrics.composerRadius, style: .continuous))
            .shadow(color: CT.rule, radius: 0, x: 0, y: 1)
            .overlay {
                RoundedRectangle(cornerRadius: metrics.composerRadius, style: .continuous)
                    .strokeBorder(dropTargeted ? CT.accent : focused ? CT.rule : .clear,
                                  lineWidth: dropTargeted ? 1.5 : 1)
            }
            .contentShape(Rectangle())
            .onTapGesture { focused = true }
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
        .photosPicker(isPresented: pickerPresented, selection: $pickerItems,
                      maxSelectionCount: max(1, remainingSlots),
                      matching: pickerFilter ?? .images, preferredItemEncoding: .compatible)
        .task { await restoreAttachments() }
        .onChange(of: composer.text) { _, text in ComposerDraftStore.shared.setText(draftKey, text) }
        .onChange(of: attachments.map(\.id)) { old, ids in rememberAttachments(old: old, ids: ids) }
        #if DEBUG
        .task { await debugSampleAttachments() }
        #endif
        .onChange(of: pickerItems) { _, items in
            guard !items.isEmpty else { return }
            pickerItems = []
            Task { await loadPicked(items) }
        }
        .onDisappear { voice.cancel() }
        .onChange(of: scenePhase) { _, phase in
            if phase != .active { voice.cancel() }
        }
        .alert("语音输入不可用", isPresented: Binding(get: { voice.alert != nil }, set: { if !$0 { voice.alert = nil } }),
               presenting: voice.alert) { info in
            if info.canOpenSettings, let url = URL(string: UIApplication.openSettingsURLString) {
                Button("打开设置") { UIApplication.shared.open(url) }
            }
            Button("好", role: .cancel) {}
        } message: { info in
            Text(info.message)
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

    /// 「+」（桌面 ChatAddMenu）：添加图片三个入口 + 会话模式单选组。不可用时给出原因。
    private var addButton: some View {
        let availability = self.availability
        let full = remainingSlots <= 0
        let mode = controls.mode
        return Button { addOpen = true } label: {
            ChatCircleIcon(symbol: "plus", active: addOpen)
        }
        .buttonStyle(.plain)
        .disabled(encoding) // 压缩中：新加的图不会进这一条，也不该被发送成功后的清理误删
        .accessibilityLabel(availability.isAvailable ? "添加" : "添加（图片不可用）")
        .accessibilityHint(availability.reason ?? "最近截图、照片图库、粘贴图片或切换模式")
        .accessibilityIdentifier("composer-attach")
        #if DEBUG
        .task { if await ChatDebugPicker.wait("add") { addOpen = true } }
        #endif
        .chatPopover(isPresented: $addOpen) {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    ChatPopoverHeader(title: "添加")
                    if let reason = availability.reason {
                        Text(reason).font(CT.font(CT.caption)).foregroundStyle(CT.textTertiary)
                            .padding(.horizontal, 8).padding(.vertical, 6)
                    } else if full {
                        Text("一条消息最多附 \(ChatAttachmentAvailability.maxImages) 张图片")
                            .font(CT.font(CT.caption)).foregroundStyle(CT.textTertiary)
                            .padding(.horizontal, 8).padding(.vertical, 6)
                    } else {
                        ChatPopoverRow(symbol: "camera.viewfinder", title: "最近截图") { pick(.screenshots) }
                        ChatPopoverRow(symbol: "photo.on.rectangle", title: "照片图库") { pick(.images) }
                        ChatPopoverRow(symbol: "doc.on.clipboard", title: "粘贴图片",
                                       disabled: !UIPasteboard.general.hasImages) {
                            addOpen = false
                            pasteImages()
                        }
                    }
                    if let mode {
                        Rectangle().fill(CT.border).frame(height: 1).padding(.vertical, 4)
                        ChatGroupRows(group: mode, disabled: controlsDisabled) { value in
                            addOpen = false
                            if value != mode.current { applyControl(mode.target, value) }
                        }
                    }
                }
                .padding(6)
            }
            .frame(width: 288, height: ChatPopoverSizing.height(groups: [mode].compactMap { $0 }, extraRows: availability.reason == nil && !full ? 3 : 2,
                                                                headers: mode == nil ? 1 : 2))
        }
    }

    private func pick(_ filter: PHPickerFilter) {
        addOpen = false
        // 等 popover 收起再弹系统相册
        Task {
            try? await Task.sleep(for: .milliseconds(350))
            pickerFilter = filter
        }
    }

    /// 上次没发出去的图片放回来（原始数据没存下的跳过）。
    private func restoreAttachments() async {
        guard !restored else { return }
        let store = ComposerDraftStore.shared
        var saved: [ComposerAttachment] = []
        for item in store.draft(draftKey).items {
            guard let data = store.blob(draftKey, item.id), var made = await ComposerAttachment.make(data: data) else { continue }
            made.id = item.id
            saved.append(made)
        }
        restored = true
        attachments = saved + attachments
        rememberAttachments(old: saved.map(\.id), ids: attachments.map(\.id))
    }

    private func rememberAttachments(old: [UUID], ids: [UUID]) {
        guard restored else { return } // 还没读完旧附件：先别用当前的空列表盖掉
        let store = ComposerDraftStore.shared
        store.setItems(draftKey, ids.map { ComposerDraft.Item(id: $0, hasBlob: true) })
        for item in attachments where !old.contains(item.id) {
            let image = item.image
            store.saveBlob(draftKey, id: item.id) { image.jpegData(compressionQuality: 0.9) }
        }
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
        default: "想问什么都可以"
        }
    }

    // MARK: - 语音

    /// 麦克风（32pt ghost 圆，同「+」）：点一下开始录音转写，再点停止；录音中红底白图标脉冲。
    /// 只改草稿，所以只读 / 压缩中禁用。
    private var micButton: some View {
        let recording = voice.phase == .recording
        let busy = voice.phase == .authorizing || voice.phase == .finishing
        return Button {
            voice.toggle { text in draft = VoiceDraft.append(text, to: draft) }
        } label: {
            Group {
                if busy {
                    ProgressView().controlSize(.small)
                } else {
                    Image(systemName: recording ? "mic.fill" : "mic")
                        .font(.system(size: 15, weight: recording ? .semibold : .regular))
                        .symbolEffect(.pulse, isActive: recording)
                }
            }
            .foregroundStyle(recording ? Color.white : CT.textSecondary)
            .frame(width: 32, height: 32)
            .background(recording ? CT.danger : .clear, in: Circle())
            .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .disabled(session.readOnly || encoding || busy)
        .opacity(session.readOnly || encoding ? 0.5 : 1)
        .accessibilityLabel(recording ? "停止语音输入" : "语音输入")
        .accessibilityHint("识别的文字会追加到输入框，不会自动发送")
        .accessibilityIdentifier("composer-mic")
    }

    /// 录音中：输入框上方一行实时识别文字。
    private var voiceStatus: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Image(systemName: "waveform")
                .foregroundStyle(CT.danger)
                .symbolEffect(.variableColor.iterative, isActive: voice.phase == .recording)
            Text(voiceStatusText)
                .foregroundStyle(voice.partial.isEmpty ? CT.textTertiary : CT.textPrimary)
                .lineLimit(3)
                .truncationMode(.head)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .font(CT.font(metrics.proseSize))
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .background(CT.danger.opacity(0.08), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .accessibilityElement(children: .combine)
    }

    private var voiceStatusText: String {
        switch voice.phase {
        case .authorizing: "正在请求麦克风与语音识别权限…"
        case .finishing: voice.partial.isEmpty ? "正在识别…" : voice.partial
        default: voice.partial.isEmpty ? "正在听…再点麦克风结束" : voice.partial
        }
    }

    /// 发送 / 停止：32pt 圆，text-primary 底 + 面板色图标（桌面同款），不可发送时 30% 透明。
    @ViewBuilder private var actionButton: some View {
        if session.isGenerating {
            Button {
                Task { await session.cancelTurn() }
            } label: {
                Image(systemName: "stop.fill")
                    .font(.system(size: 11, weight: .bold))
                    .foregroundStyle(CT.content)
                    .frame(width: 32, height: 32)
                    .background(CT.textPrimary, in: Circle())
            }
            .buttonStyle(.plain)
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
                        ProgressView().controlSize(.small).tint(CT.content)
                    } else {
                        Image(systemName: "arrow.up").font(.system(size: 15, weight: .bold))
                    }
                }
                .foregroundStyle(CT.content)
                .frame(width: 32, height: 32)
                .background(CT.textPrimary, in: Circle())
                .opacity(enabled || submitting ? 1 : 0.3)
            }
            .buttonStyle(.plain)
            .disabled(!enabled)
            .accessibilityLabel("发送")
        }
    }

    // MARK: - 会话控件

    private var controls: ChatSessionControls { ChatSessionControls(snapshot: session.state.snapshot) }

    private var controlsDisabled: Bool { session.readOnly || session.state.phase.isTerminal }

    private var engineId: String { session.state.snapshot?.engineId ?? "" }

    /// 模型选择器 + 其余配置项。ViewThatFits 依次试「全展开 → 配置项折进 ⋯ → 全折进 ⋯」。
    @ViewBuilder private var controlsBar: some View {
        let controls = self.controls
        let candidates = ChatToolbarFold.candidates(for: controls)
        if !candidates.isEmpty {
            ViewThatFits(in: .horizontal) {
                ForEach(candidates, id: \.self) { fold in
                    controlsRow(controls, fold: fold)
                }
            }
            .disabled(controlsDisabled)
        }
    }

    private func controlsRow(_ controls: ChatSessionControls, fold: ChatToolbarFold) -> some View {
        HStack(spacing: 2) {
            if fold != .allFolded, controls.hasPicker {
                ChatModelButton(engineId: engineId, controls: controls, disabled: controlsDisabled, apply: applyControl)
            }
            if fold == .full {
                ForEach(controls.extras) { group in
                    ChatSelectButton(group: group, disabled: controlsDisabled, apply: applyControl)
                }
            }
            let overflow = fold.overflowGroups(controls)
            if !overflow.isEmpty {
                ChatOverflowButton(groups: overflow, disabled: controlsDisabled, apply: applyControl)
            }
        }
        .fixedSize()
    }

    private func applyControl(_ target: ChatPickerGroup.Target, _ value: String) {
        Task {
            switch target {
            case .mode: await session.setMode(value)
            case .model: await session.setModel(value)
            case .config(let id): await session.setConfigOption(id, value: value)
            }
        }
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
