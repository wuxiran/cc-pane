import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

/// 「传输文件」：电脑发来的文件（自动下载进收件箱，QuickLook 预览 / 分享 / 删除）+ 把手机上的文件发到电脑。
struct TransfersView: View {
    let hub: ConnectionHub
    @State private var center = TransferCenter.shared
    @State private var targetId: String?
    @State private var importing = false
    @State private var photoItems: [PhotosPickerItem] = []
    @State private var preview: URL?
    @State private var sendError: String?
    @State private var preparing = 0

    /// 「文件」App 里的位置（文件夹名 = App 显示名）。
    static var filesAppLocation: String {
        "我的 \(BuildTarget.deviceName) › \(BuildTarget.isPad ? "CC-Panes Pad" : "CC-Panes") › \(TransferCenter.inboxFolderName)"
    }

    private var onlineTargets: [String] {
        hub.links.filter { $0.status.isOnline && $0.api.map { !DemoMode.isDemo($0.baseURL) } == true }.map(\.id)
    }

    private var effectiveTarget: String? {
        if let targetId, onlineTargets.contains(targetId) { return targetId }
        return onlineTargets.first { !center.unsupported.contains($0) } ?? onlineTargets.first
    }

    var body: some View {
        Form {
            sendSection
            receivedSection
            if !center.sent.isEmpty { sentSection }
        }
        .navigationTitle("传输文件")
        .navigationBarTitleDisplayMode(.inline)
        .quickLookPreview($preview)
        .fileImporter(isPresented: $importing, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            if case .success(let urls) = result { sendFiles(urls) }
        }
        .onChange(of: photoItems) { _, items in
            guard !items.isEmpty else { return }
            photoItems = []
            sendPhotos(items)
        }
        .alert("发送失败", isPresented: Binding(get: { sendError != nil }, set: { if !$0 { sendError = nil } })) {
            Button("好", role: .cancel) {}
        } message: {
            Text(sendError ?? "")
        }
        .task {
            center.markAllSeen()
            await center.poll(hub)
        }
        .onDisappear { center.markAllSeen() }
        .refreshable { await center.poll(hub) }
    }

    // MARK: 发送

    @ViewBuilder private var sendSection: some View {
        Section {
            if onlineTargets.count > 1 {
                Picker("发到", selection: Binding(get: { effectiveTarget ?? "" }, set: { targetId = $0 })) {
                    ForEach(onlineTargets, id: \.self) { id in Text(hub.name(id)).tag(id) }
                }
            }
            Button {
                importing = true
            } label: {
                Label("选择文件发到电脑", systemImage: "doc.badge.arrow.up")
            }
            .disabled(!canSend)
            PhotosPicker(selection: $photoItems, maxSelectionCount: 20, matching: .any(of: [.images, .videos])) {
                Label("选择照片 / 视频发到电脑", systemImage: "photo.badge.arrow.down")
            }
            .disabled(!canSend)
            if preparing > 0 {
                HStack {
                    ProgressView()
                    Text("正在准备 \(preparing) 个文件…").foregroundStyle(.secondary)
                }
            }
        } header: {
            Text("发送到电脑")
        } footer: {
            Text(sendFooter)
        }
    }

    private var canSend: Bool {
        guard let target = effectiveTarget else { return false }
        return !center.unsupported.contains(target)
    }

    private var sendFooter: String {
        guard let target = effectiveTarget else { return "没有在线的电脑。连上电脑后才能发送。" }
        if center.unsupported.contains(target) {
            return "「\(hub.name(target))」上的 CC-Panes 版本太旧，不支持传文件，请先升级电脑端。"
        }
        return "文件存到电脑的 ~/.cc-panes/uploads/，电脑端会弹通知。也可以在其他 App 里点「分享 → CC-Panes」直接发送。"
    }

    private func sendFiles(_ urls: [URL]) {
        guard let target = effectiveTarget else { return }
        for url in urls {
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }
            do {
                try center.send(file: url, to: target)
            } catch {
                sendError = error.localizedDescription
            }
        }
    }

    private func sendPhotos(_ items: [PhotosPickerItem]) {
        guard let target = effectiveTarget else { return }
        preparing += items.count
        for item in items {
            Task {
                defer { preparing -= 1 }
                do {
                    guard let file = try await item.loadTransferable(type: PickedFile.self) else { return }
                    defer { try? FileManager.default.removeItem(at: file.url.deletingLastPathComponent()) }
                    try center.send(file: file.url, to: target)
                } catch {
                    sendError = error.localizedDescription
                }
            }
        }
    }

    // MARK: 收到的

    @ViewBuilder private var receivedSection: some View {
        Section {
            if center.received.isEmpty {
                Text("还没有收到文件。在电脑上的文件树右键「发到手机」，或让 Agent 调用 send_to_phone，文件会自动出现在这里。")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
            ForEach(center.received) { item in
                receivedRow(item)
            }
        } header: {
            Text("收到的")
        } footer: {
            if !center.received.isEmpty {
                Text("也可以在「文件」App 的「\(Self.filesAppLocation)」里找到。")
            }
        }
    }

    @ViewBuilder private func receivedRow(_ item: LocalTransfer) -> some View {
        let url = center.localURL(item)
        Button {
            if let url { preview = url }
        } label: {
            TransferRow(item: item, subtitle: "来自 \(item.senderLabel ?? item.computerName)")
        }
        .tint(.primary)
        .contextMenu {
            if let url {
                ShareLink(item: url) { Label("分享 / 存储", systemImage: "square.and.arrow.up") }
            }
            Button("删除", systemImage: "trash", role: .destructive) { center.remove(item.id) }
        }
        .swipeActions {
            Button("删除", role: .destructive) { center.remove(item.id) }
            if let url {
                ShareLink(item: url) { Label("分享", systemImage: "square.and.arrow.up") }
                    .tint(.blue)
            }
            if case .failed = item.state {
                Button("重试") { center.retry(item.id) }.tint(.orange)
            }
        }
    }

    // MARK: 发出的

    private var sentSection: some View {
        Section("发出的") {
            ForEach(center.sent) { item in
                TransferRow(item: item, subtitle: "发到 \(item.computerName)" + (item.remotePath.map { " · \($0)" } ?? ""))
                    .contextMenu {
                        if let path = item.remotePath {
                            Button("复制电脑上的路径", systemImage: "doc.on.doc") { UIPasteboard.general.string = path }
                        }
                        Button("删除记录", systemImage: "trash", role: .destructive) { center.remove(item.id) }
                    }
                    .swipeActions {
                        Button("删除", role: .destructive) { center.remove(item.id) }
                    }
            }
        }
    }
}

/// 一行：图标 + 文件名 + 来源 / 去向 + 状态（进度条 / 失败原因）。
struct TransferRow: View {
    let item: LocalTransfer
    let subtitle: String

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: icon)
                .font(.title3)
                .foregroundStyle(tint)
                .frame(width: 28)
            VStack(alignment: .leading, spacing: 3) {
                Text(item.fileName).lineLimit(2)
                Text("\(subtitle) · \(TransferFormat.size(item.size))")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                if let note = item.note, !note.isEmpty {
                    Text(note).font(.caption).foregroundStyle(.secondary).lineLimit(3)
                }
                status
            }
        }
        .padding(.vertical, 2)
    }

    @ViewBuilder private var status: some View {
        switch item.state {
        case .running:
            ProgressView(value: item.progress)
        case .failed(let message):
            Text(message).font(.caption).foregroundStyle(.red)
        case .expired:
            Text("电脑端已撤回或文件已不在").font(.caption).foregroundStyle(.secondary)
        case .done:
            if item.kind == .received, !item.seen {
                Text("新").font(.caption2.bold()).foregroundStyle(.tint)
            }
        }
    }

    private var icon: String {
        switch item.state {
        case .failed: "exclamationmark.triangle"
        case .expired: "clock.badge.xmark"
        default: item.kind == .received ? "arrow.down.doc" : "arrow.up.doc"
        }
    }

    private var tint: Color {
        switch item.state {
        case .failed: .red
        case .expired: .secondary
        default: .accentColor
        }
    }
}

/// PhotosPicker 取原文件（不解码成图片，视频 / HEIC 原样发）。
struct PickedFile: Transferable {
    let url: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .item) { received in
            let dir = FileManager.default.temporaryDirectory.appending(path: "picked/\(UUID().uuidString)",
                                                                      directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let dest = dir.appending(path: received.file.lastPathComponent)
            try FileManager.default.copyItem(at: received.file, to: dest)
            return PickedFile(url: dest)
        }
    }
}
