import PhotosUI
import QuickLook
import SwiftUI
import UIKit

/// 阅读排版：按手机宽度折行的终端内容列表 + 底部输入栏。PTY 尺寸完全不动（电脑端看到的不受影响）。
struct ReflowTerminalView: View {
    let session: TerminalSession
    let buffer: ReflowBuffer
    let api: APIClient
    /// 会话用的 CLI（claude / codex / gemini…）：「/」面板按它列命令。
    var cliTool: String?
    /// 「选择文本」打开时定位到的逻辑行下标（nil = 未打开）。
    @Binding var selecting: Int?
    /// 更早的对话（按需加载）用：CLI、续接 id、目录。
    var share = SessionShareMeta()
    @State private var pager: TranscriptPager?
    /// 屏幕底部认出的选项菜单（`/model`、权限确认…）：在输入栏上方改成原生按钮。
    @State private var menu: TerminalMenu?
    /// 待发送的图片：选好即开始上传，显示在输入框上方（可点 × 去掉），点发送时才连同文字一起发给终端。
    @State private var attachments: [PendingAttachment] = []
    @State private var uploadError: String?
    /// 下载好的文件：用系统预览打开（预览里可「存储到文件」、分享、存到相册）。
    @State private var downloaded: URL?
    @State private var downloading: String?
    /// 输入框内容（「编辑」排队消息时放回这里）。
    @State private var composer = ComposerText()
    /// 电脑端上报的会话状态（`/api/sessions`）与取到的时间：屏幕看不出忙闲时用它。
    @State private var remoteStatus: String?
    @State private var remoteStatusAt: Date?
    /// 发送队列的当前提示（每次推进时更新）。
    @State private var hold: SendQueue.Hold?
    private var queues: SendQueueStore { SendQueueStore.shared }

    var body: some View {
        VStack(spacing: 0) {
            ReflowList(session: session, buffer: buffer, pager: pager, cwd: share.cwd,
                       onDownload: { path in download(path) }) { index in selecting = index }
                .id(pager.map { ObjectIdentifier($0) })
            if session.canWrite, let menu {
                TerminalMenuCard(menu: menu, enabled: session.isInteractive) { index in
                    sendKeys(menu.keys(toSelect: index, applicationCursor: buffer.applicationCursor))
                } cancel: {
                    session.send("\u{1b}")
                }
                .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            if session.canWrite, !queue.isEmpty {
                SendQueueStrip(items: queue.items, hold: hold, online: session.isInteractive) { id in
                    edit(id)
                } delete: { id in
                    queues.update(session.sessionId) { $0.delete(id) }
                } sendNow: { id, interrupt in
                    sendNow(id, interrupt: interrupt)
                }
                .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            // 会话已退出：再发什么都没人收，不显示输入栏
            if session.canWrite, !hasExited {
                ReflowInputBar(enabled: session.canWrite, online: session.isInteractive, lost: session.phase == .reconnecting,
                               busy: hold != nil || !queue.isEmpty, cliTool: cliTool,
                               composer: composer, draftKey: draftKey, attachments: attachments) { bytes in
                    session.send(bytes)
                } key: { bytes, label in
                    pressKey(bytes, label: label)
                } submit: { text in
                    submit(text)
                } applicationCursor: {
                    buffer.applicationCursor
                } pageKeys: { up in
                    buffer.pageKeys(up: up)
                } attach: { images in
                    add(images)
                } attachFiles: { urls in
                    addFiles(urls)
                } remove: { id in
                    attachments.removeAll { $0.id == id }
                } retry: { id in
                    retryUpload(id)
                } commands: {
                    SlashCommands.commands(for: cliTool)
                } runCommand: { name in
                    runCommand(name)
                }
            }
        }
        .background(Color.black)
        .animation(.snappy, value: menu)
        .animation(.snappy, value: queue.items)
        .onAppear {
            if pager == nil {
                let made = TranscriptPager(api: api, ptySessionId: session.sessionId)
                made.update(meta: share)
                pager = made
            }
        }
        .onChange(of: share) { _, next in
            pager?.update(meta: next)
            // 会话信息补齐了：自动取一次（之前缺信息时没发请求）
            if let pager { Task { await pager.start() } }
        }
        .quickLookPreview($downloaded)
        .overlay(alignment: .top) {
            if let downloading {
                Label("正在下载 \(downloading)…", systemImage: "arrow.down.circle")
                    .font(.footnote.weight(.medium))
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .background(.ultraThinMaterial, in: Capsule())
                    .padding(.top, 8)
            }
        }
        .onAppear { restoreDraft() }
        .onChange(of: attachments) { old, _ in rememberAttachments(old: old) }
        .onAppear {
            menu = buffer.menu
            buffer.onMenuChange = { next in menu = next }
        }
        // 自动发送：每 0.5s 看一眼屏幕 + 状态，条件满足就发队首一条
        .task(id: session.sessionId) {
            while !Task.isCancelled {
                flushQueue()
                try? await Task.sleep(for: .milliseconds(500))
            }
        }
        // 电脑端状态：有排队时 3s 一次，否则 8s 一次（屏幕看不出忙闲时才用得上）
        .task(id: session.sessionId) {
            guard session.canWrite else { return }
            while !Task.isCancelled {
                if session.isInteractive, let all = try? await api.sessions() {
                    remoteStatus = all.first { $0.sessionId == session.sessionId }?.status
                    remoteStatusAt = .now
                }
                try? await Task.sleep(for: .seconds(queue.isEmpty ? 8 : 3))
            }
        }
        // 重新连上：断网时没传上去的附件自动重传
        .onChange(of: session.isInteractive) { _, online in
            if online { retryFailedUploads() }
        }
        .sheet(isPresented: Binding(get: { selecting != nil }, set: { if !$0 { selecting = nil } })) {
            ReflowSelectSheet(lines: buffer.lines.map(\.text.string), anchor: selecting ?? 0)
        }
        .alert("没有成功", isPresented: Binding(get: { uploadError != nil }, set: { if !$0 { uploadError = nil } })) {
            Button("好") {}
        } message: {
            Text(uploadError ?? "")
        }
    }

    private var queue: SendQueue { queues.queue(session.sessionId) }
    private var hasExited: Bool { if case .exited = session.phase { true } else { false } }
    private var draftKey: String { ComposerDraftStore.terminalKey(session.sessionId) }

    /// 上次没发出去的文字和附件放回来；没传完的附件接着传。
    private func restoreDraft() {
        let store = ComposerDraftStore.shared
        let saved = store.draft(draftKey)
        if composer.text.isEmpty { composer.text = saved.restorableText }
        guard attachments.isEmpty else { return }
        attachments = saved.items.compactMap { item in
            let icon = item.fileName.map { FileAttachment.icon(for: URL(fileURLWithPath: $0)) }
            if let path = item.remotePath {
                let image = icon ?? store.blob(draftKey, item.id).flatMap(UIImage.init(data:)).map { ImageAttachment.thumbnail($0) }
                return PendingAttachment(id: item.id, thumbnail: image ?? FileAttachment.icon(for: URL(fileURLWithPath: path)),
                                         fileName: item.fileName, path: path)
            }
            guard let data = store.blob(draftKey, item.id) else { return nil }
            if let name = item.fileName, let icon {
                return PendingAttachment(id: item.id, thumbnail: icon, fileName: name, upload: .file(data, name: name), failed: true)
            }
            guard let image = UIImage(data: data) else { return nil }
            return PendingAttachment(id: item.id, thumbnail: ImageAttachment.thumbnail(image), upload: .image(data), failed: true)
        }
        if session.isInteractive { retryFailedUploads() }
    }

    private func rememberAttachments(old: [PendingAttachment]) {
        let store = ComposerDraftStore.shared
        let blobs = Set(store.draft(draftKey).items.filter(\.hasBlob).map(\.id))
        store.setItems(draftKey, attachments.map { item in
            // 图片传完后原图仍留着（重开时要显示缩略图）；文件传完只需要路径
            let keeps = item.upload != nil || (item.fileName == nil && blobs.contains(item.id))
            return ComposerDraft.Item(id: item.id, fileName: item.fileName, remotePath: item.path, hasBlob: keeps)
        })
        let known = Set(old.map(\.id)).union(blobs)
        for item in attachments where !known.contains(item.id) {
            guard let upload = item.upload else { continue }
            store.saveBlob(draftKey, id: item.id) {
                switch upload {
                case .image(let data), .file(let data, _): data
                }
            }
        }
    }

    /// 此刻的会话情况：屏幕（实时）+ 电脑端状态（20s 内的才算）+ 菜单 + 连接。
    private func activity() -> CLIActivity {
        let fresh = remoteStatusAt.map { Date.now.timeIntervalSince($0) < 20 } ?? false
        return CLIActivity(screen: CLIBusyDetector.verdict(screen: buffer.screenText()),
                           status: fresh ? remoteStatus : nil,
                           menuOpen: buffer.menu != nil,
                           connected: session.isInteractive)
    }

    /// 推进队列：到点就发队首一条。
    private func flushQueue() {
        guard session.canWrite else { return }
        let now = Date.now
        let current = activity()
        let next = queues.update(session.sessionId) { $0.tick(current, now: now) }
        let reason = queues.queue(session.sessionId).hold(current, now: now)
        if reason != hold { hold = reason }
        if let next { deliver(next) }
    }

    /// 按键栏的控制键：断网时排进队列（恢复后按顺序补发），连着时照常直发。
    private func pressKey(_ bytes: String, label: String) {
        let current = activity()
        if queues.queue(session.sessionId).shouldQueueKey(current) {
            queues.update(session.sessionId) { $0.enqueue(.key(bytes, label: label)) }
        } else {
            session.send(bytes)
        }
    }

    /// 发一条（文字 + 附件）：忙 / 断网 / 前面还有排着的 → 进队列，否则直接写进终端。
    private func enqueueOrSend(_ message: QueuedMessage) {
        let current = activity()
        let queued = queues.update(session.sessionId) { queue in
            queue.shouldQueue(current) ? queue.enqueue(message) : false
        }
        if !queued { deliver(message) }
    }

    /// 「编辑」：拿回输入框（附件按已上传的路径放回待发送区）。
    private func edit(_ id: UUID) {
        guard let message = queues.update(session.sessionId, { $0.takeForEdit(id) }) else { return }
        if message.isKey { return }
        composer.text = composer.text.isEmpty ? message.text : composer.text + " " + message.text
        for path in message.paths {
            let name = (path as NSString).lastPathComponent
            attachments.append(PendingAttachment(thumbnail: FileAttachment.icon(for: URL(fileURLWithPath: path)),
                                                 fileName: name, path: path))
        }
    }

    /// 「立即发送」：现在就写进终端（Claude Code 忙时会自己排在它的队列里）；
    /// 「打断后发送」：先 esc 打断当前这一轮，停 300ms 再发。
    private func sendNow(_ id: UUID, interrupt: Bool) {
        guard session.isInteractive,
              let message = queues.update(session.sessionId, { $0.takeForSendNow(id, at: .now) }) else { return }
        deliver(message, interrupt: interrupt)
    }

    /// 按键逐个发（一次发一串时部分 TUI 只认第一个方向键）。
    private func sendKeys(_ keys: [String]) {
        Task {
            for (index, key) in keys.enumerated() {
                if index > 0 { try? await Task.sleep(for: .milliseconds(35)) }
                session.send(key)
            }
        }
    }

    /// 斜杠命令：与发送同一条路（命令文字、停一下、再回车；一起发时会被当成粘贴，补全菜单不弹、命令不执行）。
    /// CLI 忙或断网时同样排队。
    private func runCommand(_ name: String) {
        enqueueOrSend(QueuedMessage(text: name))
    }

    /// 选好图片：先放进待发送区，后台上传（存到电脑的 `~/.cc-panes/screenshots/`）。
    private func add(_ images: [UIImage]) {
        for image in images {
            guard let data = ImageAttachment.jpeg(image) else { continue }
            let item = PendingAttachment(thumbnail: ImageAttachment.thumbnail(image), upload: .image(data))
            attachments.append(item)
            upload(item)
        }
    }

    /// 选好文件：读出来放进待发送区，后台上传（存到电脑的 `~/.cc-panes/uploads/`）。
    private func addFiles(_ urls: [URL]) {
        for url in urls {
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }
            let name = url.lastPathComponent
            guard let data = try? Data(contentsOf: url) else {
                uploadError = "读不出「\(name)」。"
                continue
            }
            guard data.count <= FileAttachment.maxBytes else {
                uploadError = "「\(name)」超过 25 MB，太大了。"
                continue
            }
            let item = PendingAttachment(thumbnail: FileAttachment.icon(for: url), fileName: name,
                                         upload: .file(data, name: name))
            attachments.append(item)
            upload(item)
        }
    }

    /// 上传一个附件。网络错误不丢：标成「重试」，重新连上后自动再传；其他错误照旧去掉并提示。
    private func upload(_ item: PendingAttachment) {
        guard let source = item.upload else { return }
        if let index = attachments.firstIndex(where: { $0.id == item.id }) { attachments[index].failed = false }
        Task {
            do {
                let path = switch source {
                case .image(let data): try await api.uploadImage(data)
                case .file(let data, let name): try await api.uploadFile(data, fileName: name)
                }
                if let index = attachments.firstIndex(where: { $0.id == item.id }) {
                    attachments[index].path = path
                    attachments[index].upload = nil
                }
            } catch {
                if PendingAttachment.isRetryable(error) {
                    if let index = attachments.firstIndex(where: { $0.id == item.id }) { attachments[index].failed = true }
                } else {
                    attachments.removeAll { $0.id == item.id }
                    reportUploadError(error)
                }
            }
        }
    }

    private func retryUpload(_ id: UUID) {
        if let item = attachments.first(where: { $0.id == id && $0.failed }) { upload(item) }
    }

    private func retryFailedUploads() {
        for item in attachments where item.failed { upload(item) }
    }

    /// 下载电脑上的文件，下好后用系统预览打开。
    private func download(_ path: String) {
        guard downloading == nil else { return }
        downloading = (path as NSString).lastPathComponent
        Task {
            defer { downloading = nil }
            do {
                downloaded = try await api.downloadFile(path)
            } catch APIError.http(let status, let message) {
                uploadError = status == 400 && message.contains("too large")
                    ? "文件超过 10 MB，手机上下载不了。"
                    : (status == 404 || message.contains("No such file") ? "电脑上找不到这个文件：\(path)" : message)
            } catch {
                uploadError = error.localizedDescription
            }
        }
    }

    private func reportUploadError(_ error: Error) {
        if case APIError.http(404, _) = error {
            uploadError = "电脑端的 CC-Panes 版本太旧，还不支持从手机上传，更新桌面端后再试。"
        } else {
            uploadError = error.localizedDescription
        }
    }

    /// 点发送：已上传好的附件 + 文字打成一条，忙 / 断网时进队列，否则直接发。只按回车（没文字没附件）照常直发。
    private func submit(_ text: String) {
        let paths = attachments.compactMap(\.path)
        attachments.removeAll { $0.path != nil }
        if text.isEmpty, paths.isEmpty {
            pressKey("\r", label: "⏎")
            return
        }
        enqueueOrSend(QueuedMessage(text: text, paths: paths))
    }

    /// 写进终端：先把图片路径按粘贴写进终端（与桌面在终端里粘贴图片同一个效果，程序开了括号粘贴时包上 200~/201~），
    /// 再发文字，最后单独发回车（一起发时部分 TUI 会把回车当作粘贴内容里的换行）。
    /// `interrupt`：先 esc 打断当前这一轮，等 300ms。
    private func deliver(_ message: QueuedMessage, interrupt: Bool = false) {
        let bracketed = buffer.bracketedPaste
        Task {
            if interrupt {
                session.send("\u{1b}")
                try? await Task.sleep(for: .milliseconds(300))
            }
            if let keys = message.keys {
                session.send(keys)
                return
            }
            if !message.paths.isEmpty {
                let joined = message.paths.joined(separator: " ") + " "
                session.send(bracketed ? "\u{1b}[200~" + joined + "\u{1b}[201~" : joined)
                try? await Task.sleep(for: .milliseconds(60))
            }
            if !message.text.isEmpty {
                session.send(TerminalPaste.payload(message.text, bracketed: bracketed))
                try? await Task.sleep(for: .milliseconds(80))
            }
            session.send("\r")
        }
    }
}

/// 输入框上方的一个待发送附件（图片或文件）。
struct PendingAttachment: Identifiable, Equatable {
    /// 还没传上去时留着原始数据（断网失败后重传用）。
    enum Upload: Equatable {
        case image(Data)
        case file(Data, name: String)
    }

    var id = UUID()
    var thumbnail: UIImage
    /// 文件附件的原文件名（图片为 nil）。
    var fileName: String? = nil
    /// 上传完成后电脑上的路径；nil = 还在上传 / 失败待重传。
    var path: String?
    var upload: Upload? = nil
    /// 因网络失败待重传（显示「重试」，重新连上自动重传）。
    var failed = false

    var isUploading: Bool { path == nil && !failed }

    /// 网络类错误：值得重传，不丢附件。
    static func isRetryable(_ error: Error) -> Bool {
        if let api = error as? APIError { return api.isNetwork }
        return error is URLError
    }
}

/// 终端输入栏点开的大图：打开那一刻取好的图源 + 起始页。
private struct TerminalImagePreview: Identifiable {
    let id = UUID()
    let sources: [ImagePreviewSource]
    let start: Int
}

/// 输入栏上方的发送队列：每条一行（摘要 + 操作菜单），顶上一行说明为什么还没发。
private struct SendQueueStrip: View {
    let items: [QueuedMessage]
    let hold: SendQueue.Hold?
    let online: Bool
    let edit: (UUID) -> Void
    let delete: (UUID) -> Void
    let sendNow: (UUID, Bool) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label(SendQueueCaption.text(hold: hold, count: items.count), systemImage: icon)
                .font(.caption.weight(.medium))
                .foregroundStyle(hold == .disconnected || hold == .menu ? Color.orange : Color.white.opacity(0.7))
            ScrollView {
                VStack(spacing: 4) {
                    ForEach(items) { item in row(item) }
                }
            }
            .frame(maxHeight: items.count > 3 ? 132 : nil)
            .fixedSize(horizontal: false, vertical: items.count <= 3)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(white: 0.1))
    }

    private var icon: String {
        switch hold {
        case .disconnected: "wifi.slash"
        case .menu: "list.bullet.rectangle"
        default: "tray.full"
        }
    }

    private func row(_ item: QueuedMessage) -> some View {
        HStack(spacing: 8) {
            Text(item.summary)
                .font(.footnote)
                .foregroundStyle(.white)
                .lineLimit(2)
                .frame(maxWidth: .infinity, alignment: .leading)
            Menu {
                Button("立即发送", systemImage: "paperplane") { sendNow(item.id, false) }
                    .disabled(!online)
                if !item.isKey {
                    Button("打断后发送", systemImage: "bolt") { sendNow(item.id, true) }
                        .disabled(!online)
                    Button("编辑", systemImage: "pencil") { edit(item.id) }
                }
                Button("删除", systemImage: "trash", role: .destructive) { delete(item.id) }
            } label: {
                Image(systemName: "ellipsis.circle")
                    .font(.system(size: 20))
                    .frame(width: 36, height: 32)
            }
            .accessibilityLabel("排队消息操作")
        }
        .padding(.leading, 10)
        .padding(.vertical, 2)
        .background(Color.white.opacity(0.08), in: RoundedRectangle(cornerRadius: 10))
    }
}

/// 文件附件：大小上限（与电脑端一致）与列表图标。
enum FileAttachment {
    static let maxBytes = 25 * 1024 * 1024

    static func icon(for url: URL) -> UIImage {
        let ext = url.pathExtension.lowercased()
        let symbol: String
        switch ext {
        case "pdf": symbol = "doc.richtext"
        case "zip", "gz", "tgz", "tar", "7z", "rar": symbol = "doc.zipper"
        case "txt", "md", "log", "csv", "json", "yaml", "yml", "xml": symbol = "doc.text"
        case "png", "jpg", "jpeg", "heic", "gif", "webp": symbol = "photo"
        default: symbol = "doc"
        }
        let config = UIImage.SymbolConfiguration(pointSize: 26, weight: .regular)
        return UIImage(systemName: symbol, withConfiguration: config)?
            .withTintColor(.white, renderingMode: .alwaysOriginal) ?? UIImage()
    }
}

/// 上传前压缩：长边不超过 2048px、JPEG 0.85（原图常有 3～8MB，压完一般几百 KB）。
enum ImageAttachment {
    static let maxSide: CGFloat = 2048

    static func jpeg(_ image: UIImage, quality: CGFloat = 0.85) -> Data? {
        let size = image.size
        let scale = min(1, maxSide / max(size.width, size.height, 1))
        let target = CGSize(width: (size.width * scale).rounded(), height: (size.height * scale).rounded())
        let format = UIGraphicsImageRendererFormat.default()
        format.scale = 1
        let resized = UIGraphicsImageRenderer(size: target, format: format).image { _ in
            image.draw(in: CGRect(origin: .zero, size: target))
        }
        return resized.jpegData(compressionQuality: quality)
    }

    /// 输入栏上的小缩略图。
    static func thumbnail(_ image: UIImage, side: CGFloat = 120) -> UIImage {
        let size = image.size
        let scale = side / max(min(size.width, size.height), 1)
        let target = CGSize(width: size.width * scale, height: size.height * scale)
        return UIGraphicsImageRenderer(size: target).image { _ in image.draw(in: CGRect(origin: .zero, size: target)) }
    }
}

/// UITableView 承载逻辑行：原生滚动（120Hz），只重配内容变了的行；在底部时新输出自动跟到底。
private struct ReflowList: UIViewRepresentable {
    let session: TerminalSession
    let buffer: ReflowBuffer
    let pager: TranscriptPager?
    let cwd: String?
    let onDownload: (String) -> Void
    let onSelectText: (Int) -> Void

    func makeUIView(context: Context) -> ReflowTableView {
        let view = ReflowTableView()
        view.onSelectText = onSelectText
        view.onDownload = onDownload
        view.cwd = cwd
        view.onLoadEarlier = { [weak session, weak buffer] in
            // 全部历史可能远超 3000 行：放大回滚再拉
            buffer?.scrollbackLimit = ReflowBuffer.expandedScrollback
            session?.loadAllHistory()
        }
        view.onRefresh = { [weak session, weak buffer] in
            buffer?.scrollbackLimit = ReflowBuffer.scrollback
            session?.refreshScreen()
        }
        if let pager {
            view.onReachTop = { [weak pager] in
                guard let pager else { return }
                Task { await pager.requestEarlier() }
            }
            view.onScrollBack = { [weak pager] in
                guard let pager else { return }
                Task { await pager.refreshLatest() }
            }
            pager.onPrepend = { [weak view] rows in view?.prependTranscript(rows) }
            pager.onReplace = { [weak view] rows in view?.setTranscript(rows) }
            pager.onStatus = { [weak view] status in view?.setTranscriptStatus(status) }
            view.setTranscriptStatus(pager.status)
        }
        session.sink = buffer
        buffer.onUpdate = { [weak view, weak buffer] lines in
            view?.apply(lines)
            view?.setFullScreen(buffer?.isFullScreenApp ?? false)
        }
        view.apply(buffer.lines)
        view.setFullScreen(buffer.isFullScreenApp)
        return view
    }

    func updateUIView(_ view: ReflowTableView, context: Context) {
        view.setHistory(session.history)
        view.cwd = cwd
        // 会话信息（CLI、续接 id）按启动记录补齐后这里会重绘：开始加载（先缓存、再合并电脑上的新消息）
        if let pager { Task { await pager.start() } }
    }
}

@MainActor
final class ReflowTableView: UIView, UITableViewDelegate, UITableViewDataSource {
    private let table = UITableView(frame: .zero, style: .plain)
    /// 第 0 段：对话记录（下拉按需加载，接在最上面）；第 1 段：终端画面的逻辑行。
    private var transcript: [ReflowLine] = []
    private var lines: [ReflowLine] = []
    /// 下拉时触发（加载更早的对话）。
    var onReachTop: (() -> Void)?
    /// 用户往上翻、离开了底部（补上这期间新出的对话）。
    var onScrollBack: (() -> Void)?
    /// 长按菜单「下载 xxx」：行里认出的电脑文件路径。
    var onDownload: ((String) -> Void)?
    /// 会话工作目录（补全相对路径）。
    var cwd: String?
    /// 长按菜单「选择文本…」：打开可自由框选的全文，定位到该行。
    var onSelectText: ((Int) -> Void)?
    /// 顶部「加载更早的输出」。
    var onLoadEarlier: (() -> Void)?
    /// 下拉刷新：丢掉手机缓存，从电脑重新拉快照重建画面。
    var onRefresh: (() -> Void)?
    private let header = HistoryHeader()
    private let refresh = UIRefreshControl()
    /// 用户是否停在底部（停在底部时新输出自动滚到底；往上翻时不打扰）。
    private var followsBottom = true

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .black
        table.backgroundColor = .black
        table.separatorStyle = .none
        table.allowsSelection = false
        table.rowHeight = UITableView.automaticDimension
        table.estimatedRowHeight = 18
        table.keyboardDismissMode = .interactive
        table.contentInset = UIEdgeInsets(top: 6, left: 0, bottom: 6, right: 0)
        table.register(ReflowCell.self, forCellReuseIdentifier: ReflowCell.id)
        table.delegate = self
        table.dataSource = self
        // 失败 / 不可用时胶囊带一行原因（副标题），留够两行的高度
        header.frame = CGRect(x: 0, y: 0, width: 320, height: 64)
        header.onTap = { [weak self] in self?.onLoadEarlier?() }
        header.onLoadTranscript = { [weak self] in self?.onReachTop?() }
        table.tableHeaderView = header
        refresh.tintColor = .lightGray
        refresh.attributedTitle = NSAttributedString(string: "松手加载更早的对话",
                                                     attributes: [.foregroundColor: UIColor.lightGray])
        refresh.addTarget(self, action: #selector(pulledToRefresh), for: .valueChanged)
        table.refreshControl = refresh
        addSubview(table)
    }

    /// 下拉：加载更早的对话（对话记录不可用时加载更早的终端输出）。刷新画面在长按菜单里。
    @objc private func pulledToRefresh() {
        if header.transcript?.actionable == true {
            onReachTop?()
        } else if !header.fullScreen, header.state == .partial {
            onLoadEarlier?()
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) { [weak self] in self?.refresh.endRefreshing() }
    }

    func setHistory(_ state: TerminalSession.HistoryState) {
        header.state = state
    }

    /// 全屏程序：终端里只有当前一屏（对话记录不可用时顶部如实说明）。
    func setFullScreen(_ on: Bool) {
        header.fullScreen = on
    }

    func setTranscriptStatus(_ status: TranscriptPager.Status) {
        header.transcript = status
    }

    /// 整段对话换成新的（缓存 + 电脑上的新消息）：停在底部就仍在底部，否则保持正在看的内容不跳。
    func setTranscript(_ rows: [ReflowLine]) {
        let stick = followsBottom
        let old = transcript
        // 开头没变的行留着不动，只换后面变了的：整表重载会丢掉已量好的行高，画面会跳
        var common = 0
        while common < old.count, common < rows.count, old[common].text.isEqual(to: rows[common].text) { common += 1 }
        let anchor = table.indexPathsForVisibleRows?.min()
        let above = anchor.map { table.rectForRow(at: $0).minY - table.contentOffset.y } ?? 0
        transcript = rows
        UIView.performWithoutAnimation {
            if window == nil {
                table.reloadData()
            } else {
                table.performBatchUpdates {
                    table.deleteRows(at: (common..<old.count).map { IndexPath(row: $0, section: 0) }, with: .none)
                    table.insertRows(at: (common..<rows.count).map { IndexPath(row: $0, section: 0) }, with: .none)
                }
            }
            table.layoutIfNeeded()
        }
        if stick {
            scrollToBottom()
        } else if var anchor {
            if anchor.section == 0, anchor.row >= common { anchor.row = min(anchor.row, rows.count - 1) }
            guard anchor.row >= 0, anchor.row < table.numberOfRows(inSection: anchor.section) else { return }
            // 行高是边排边量的：先滚到那一行量准，再对齐到原来的位置
            UIView.performWithoutAnimation {
                table.scrollToRow(at: anchor, at: .top, animated: false)
                table.layoutIfNeeded()
                table.contentOffset.y = max(-table.adjustedContentInset.top, table.rectForRow(at: anchor).minY - above)
            }
        }
    }

    /// 第一条可见行的文字和它离顶部的距离（测试用）。
    var topVisible: (text: String, offset: CGFloat)? {
        guard let path = table.indexPathsForVisibleRows?.min(), let line = line(at: path) else { return nil }
        return (line.text.string, table.rectForRow(at: path).minY - table.contentOffset.y)
    }

    /// 滚到对话记录的某一行并停在那里（测试用）。
    func scrollTranscript(to row: Int) {
        followsBottom = false
        table.scrollToRow(at: IndexPath(row: row, section: 0), at: .top, animated: false)
        table.layoutIfNeeded()
    }

    /// 把更早的一页对话接到最上面，保持用户正在看的内容不跳。
    func prependTranscript(_ rows: [ReflowLine]) {
        guard !rows.isEmpty else { return }
        let oldHeight = table.contentSize.height
        let oldOffset = table.contentOffset.y
        transcript = rows + transcript
        UIView.performWithoutAnimation {
            table.performBatchUpdates {
                table.insertRows(at: (0..<rows.count).map { IndexPath(row: $0, section: 0) }, with: .none)
            }
            table.layoutIfNeeded()
        }
        table.contentOffset.y = oldOffset + (table.contentSize.height - oldHeight)
    }


    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        if table.frame != bounds {
            let stick = followsBottom
            table.frame = bounds
            if stick { scrollToBottom() }
        }
    }

    func numberOfSections(in tableView: UITableView) -> Int { 2 }

    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        section == 0 ? transcript.count : lines.count
    }

    private func line(at indexPath: IndexPath) -> ReflowLine? {
        let rows = indexPath.section == 0 ? transcript : lines
        return rows.indices.contains(indexPath.row) ? rows[indexPath.row] : nil
    }

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: ReflowCell.id, for: indexPath) as! ReflowCell
        if let line = line(at: indexPath) { cell.configure(line) }
        return cell
    }

    /// 增量更新：逻辑行 id 是递增的绝对行号——头部被裁掉的删、尾部新出现的插、中间内容变了的就地重配。
    /// 对不上这个形状（换网格 / 重连后整屏重来）才整表重载。
    func apply(_ next: [ReflowLine]) {
        let old = lines
        let stick = followsBottom
        guard window != nil, !old.isEmpty, let first = next.first,
              let drop = old.firstIndex(where: { $0.id == first.id }) else {
            lines = next
            table.reloadData()
            if stick { scrollToBottom() }
            return
        }
        var common = 0
        while drop + common < old.count, common < next.count, old[drop + common].id == next[common].id { common += 1 }
        let removedTail = old.count - drop - common
        let inserted = next.count - common
        let changed = (0..<common).filter { old[drop + $0] != next[$0] }
        if drop == 0, removedTail == 0, inserted == 0, changed.isEmpty { return }
        lines = next
        UIView.performWithoutAnimation {
            table.performBatchUpdates {
                // 删除用旧下标，插入 / 重配用新下标（UITableView 批量更新的约定）
                var deletes = (0..<drop).map { IndexPath(row: $0, section: 1) }
                deletes += (drop + common..<old.count).map { IndexPath(row: $0, section: 1) }
                if !deletes.isEmpty { table.deleteRows(at: deletes, with: .none) }
                if inserted > 0 {
                    table.insertRows(at: (common..<next.count).map { IndexPath(row: $0, section: 1) }, with: .none)
                }
                if !changed.isEmpty {
                    table.reconfigureRows(at: changed.map { IndexPath(row: $0 + drop, section: 1) })
                }
            }
        }
        if stick { scrollToBottom() }
    }

    private func scrollToBottom() {
        for section in [1, 0] {
            let rows = table.numberOfRows(inSection: section)
            guard rows > 0 else { continue }
            table.scrollToRow(at: IndexPath(row: rows - 1, section: section), at: .bottom, animated: false)
            return
        }
    }

    // MARK: 长按菜单：复制

    func tableView(_ tableView: UITableView, contextMenuConfigurationForRowAt indexPath: IndexPath,
                   point: CGPoint) -> UIContextMenuConfiguration? {
        guard let picked = self.line(at: indexPath) else { return nil }
        let row = indexPath.section == 1 ? indexPath.row : 0
        let line = picked.text.string
        let files = FilePathDetector.paths(in: line, cwd: cwd)
        return UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { [weak self] _ in
            let downloads = files.map { path in
                UIAction(title: "下载 \((path as NSString).lastPathComponent)",
                         subtitle: path, image: UIImage(systemName: "arrow.down.circle")) { _ in
                    self?.onDownload?(path)
                }
            }
            return UIMenu(children: [UIMenu(options: .displayInline, children: downloads)] + [
                UIAction(title: "复制这一行", image: UIImage(systemName: "doc.on.doc")) { _ in
                    UIPasteboard.general.string = line
                },
                UIAction(title: "复制当前屏幕", image: UIImage(systemName: "rectangle.on.rectangle")) { _ in
                    UIPasteboard.general.string = self?.visibleText()
                },
                UIAction(title: "选择文本…", image: UIImage(systemName: "selection.pin.in.out")) { _ in
                    self?.onSelectText?(row)
                },
                UIAction(title: "刷新画面", image: UIImage(systemName: "arrow.clockwise")) { _ in
                    self?.onRefresh?()
                },
            ])
        }
    }

    /// 当前可见的几行（整行）拼成的文本。
    func visibleText() -> String {
        let paths = (table.indexPathsForVisibleRows ?? []).sorted()
        return paths.compactMap { line(at: $0)?.text.string }.joined(separator: "\n")
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        // 只认用户手势带来的滚动；程序滚到底不改判定
        guard scrollView.isTracking || scrollView.isDecelerating else { return }
        let bottom = scrollView.contentSize.height + scrollView.adjustedContentInset.bottom - scrollView.bounds.height
        followsBottom = scrollView.contentOffset.y >= bottom - 24
        if !followsBottom { onScrollBack?() }
        // 往上划到顶部胶囊附近：还有更早的就自动接着取（失败后不自动重试，免得反复请求；点胶囊重试）
        if header.transcript == .more, !refresh.isRefreshing,
           scrollView.contentOffset.y + scrollView.adjustedContentInset.top < header.frame.maxY {
            onReachTop?()
        }
    }
}

private final class ReflowCell: UITableViewCell {
    static let id = "reflow"
    private let label = UILabel()

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        backgroundColor = .black
        contentView.backgroundColor = .black
        label.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(label)
        NSLayoutConstraint.activate([
            label.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 8),
            label.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -8),
            label.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 1),
            label.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -1),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    func configure(_ line: ReflowLine) {
        // 空行也要占一行高
        label.attributedText = line.text.length == 0
            ? NSAttributedString(string: " ", attributes: [.font: TerminalCellMetrics.font(TerminalFontLimits.comfortable)])
            : line.text
        label.numberOfLines = line.isRule ? 1 : 0
        // 正文按词折行；表格 / 框线 / 对齐的列按字符折，免得错位更多
        label.lineBreakMode = line.isRule ? .byClipping
            : ReflowText.isColumnar(line.text.string) ? .byCharWrapping : .byWordWrapping
    }
}

/// 底部输入栏：常用控制键一排 + 文本框（回车发送并按 Enter）。
private struct ReflowInputBar: View {
    let enabled: Bool
    /// 已连上（断网时仍可输入，发出的内容进队列）。
    let online: Bool
    /// 连上过又断了（第一次连接、刚回前台不算断）。
    let lost: Bool
    /// CLI 忙或队列里还有：发送会进队列（发送键换成「排队」图标）。
    let busy: Bool
    /// 会话的 CLI（「更多」面板把对应的快捷键组排在最前）。
    let cliTool: String?
    @Bindable var composer: ComposerText
    let draftKey: String
    let attachments: [PendingAttachment]
    /// 直接写进终端（方向键 / 翻页：断网时丢弃，补发没有意义）。
    let send: (String) -> Void
    /// 控制键（esc / ⌃C / Tab / ⏎…）：断网时进队列。参数：字节、显示名。
    let key: (String, String) -> Void
    /// 发送输入框内容（连同待发送图片）。
    let submit: (String) -> Void
    let applicationCursor: () -> Bool
    /// 翻一页的按键序列（true = 往上）。
    let pageKeys: (Bool) -> String
    let attach: ([UIImage]) -> Void
    let attachFiles: ([URL]) -> Void
    let remove: (UUID) -> Void
    /// 断网没传上去的附件：点一下重传。
    let retry: (UUID) -> Void
    /// 「/」面板的命令表（按会话的 CLI）。
    let commands: () -> [SlashCommands.Command]
    let runCommand: (String) -> Void
    private var text: String {
        get { composer.text }
        nonmutating set { composer.text = newValue }
    }
    /// 剪贴板里有没有图片。查一次要跨进程，不能每敲一个字就查：只在出现、回到前台、剪贴板变化时更新。
    @State private var canPasteImage = false
    @FocusState private var focused: Bool
    @State private var pickingPhotos = false
    @State private var pickingFiles = false
    @State private var picked: [PhotosPickerItem] = []
    @State private var takingPhoto = false
    /// 正在全屏看的待发送图片。
    @State private var previewing: TerminalImagePreview?
    /// 语音输入（与对话输入框同一套 `VoiceTranscriber`）：识别中的文字实时显示在输入框里，不自动发送。
    @State private var voice = VoiceTranscriber()
    /// 开始录音时输入框里原有的内容（识别结果接在它后面）；nil = 不在录音。
    @State private var voiceBase: String?
    @Environment(\.scenePhase) private var scenePhase
    /// 「更多」面板。
    @State private var showingMore = false
    /// 锁定的粘滞修饰键：下一个按键栏 / 面板里的键或键盘上敲的字符带上它。
    @State private var sticky: StickyModifier?
    @State private var pins = TerminalKeyPins.shared
    /// 点「/」打开的命令面板（输入框里打 `/` 也会出现）。
    @State private var browsingCommands = false
    /// 打着 `/…` 时手动收起了面板；命令打完或删掉后复位。
    @State private var commandsDismissed = false
    /// 等确认的命令。
    @State private var confirming: SlashCommands.Command?
    /// 正在由菜单插入换行（不是按回车）。
    @State private var insertingNewline = false

    private struct Key: Identifiable {
        var label: String
        var bytes: String?
        var arrow: Character?
        /// 翻页：+1 往上，-1 往下（全屏程序发滚轮，其他发 PgUp / PgDn）。
        var page: Int = 0
        var id: String { label }
    }

    private let keys: [Key] = [
        Key(label: "esc", bytes: "\u{1b}"),
        Key(label: "⌃C", bytes: "\u{03}"),
        Key(label: "⇧Tab", bytes: "\u{1b}[Z"),
        Key(label: "Tab", bytes: "\t"),
        Key(label: "↑", arrow: "A"),
        Key(label: "↓", arrow: "B"),
        Key(label: "←", arrow: "D"),
        Key(label: "→", arrow: "C"),
        Key(label: "⌫", bytes: "\u{7f}"),
        Key(label: "⏎", bytes: "\r"),
        Key(label: "⌃O", bytes: "\u{0f}"),
        Key(label: "⌃R", bytes: "\u{12}"),
    ]

    var body: some View {
        VStack(spacing: 6) {
            if !shownCommands.isEmpty {
                SlashCommandPanel(commands: shownCommands) { pick($0) }
            }
            if !attachments.isEmpty { attachmentStrip }
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    if let sticky {
                        Button { self.sticky = nil } label: {
                            Label("\(sticky.symbol) 已锁定", systemImage: "xmark.circle.fill")
                                .labelStyle(.titleAndIcon)
                        }
                        .font(.system(size: 13, weight: .semibold))
                        .padding(.horizontal, 10)
                        .frame(minHeight: 36)
                        .background(Color.accentColor, in: RoundedRectangle(cornerRadius: 8))
                        .foregroundStyle(.white)
                        .accessibilityLabel("\(sticky.label) 已锁定，下一个键带上它；点按取消")
                    }
                    ForEach(keys) { key in
                        keyCap(key.label) { press(key) }
                    }
                    // 从「更多」面板固定过来的键
                    ForEach(pins.keys) { key in
                        keyCap(key.label) { pressExtra(key) }
                            .accessibilityIdentifier("pinned-key-\(key.id)")
                    }
                    Button {
                        TerminalKeyFeedback.tap()
                        showingMore = true
                    } label: {
                        Image(systemName: "square.grid.3x3.fill")
                            .font(.system(size: 14, weight: .semibold))
                            .frame(minWidth: 44, minHeight: 36)
                            .background(Color.white.opacity(0.12), in: RoundedRectangle(cornerRadius: 8))
                            .foregroundStyle(.white)
                    }
                    .accessibilityLabel("更多按键")
                    .accessibilityIdentifier("terminal-more-keys")
                }
                .padding(.horizontal, 8)
            }
            .sheet(isPresented: $showingMore) {
                TerminalMorePanel(cliTool: cliTool, armed: sticky) { key in pressExtra(key) }
            }
            HStack(alignment: .bottom, spacing: 8) {
                attachMenu
                commandMenu
                HStack(alignment: .bottom, spacing: 4) {
                    TextField(voice.isActive ? voicePlaceholder : placeholder, text: $composer.text, axis: .vertical)
                        .lineLimit(1...8)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .focused($focused)
                        .submitLabel(.send)
                        .accessibilityIdentifier("terminal-input")
                    micButton
                }
                .padding(.leading, 12)
                .padding(.trailing, 4)
                .padding(.vertical, 4)
                .frame(minHeight: 36)
                .background(Color.white.opacity(0.1), in: RoundedRectangle(cornerRadius: 18))
                .overlay {
                    if voice.phase == .recording {
                        RoundedRectangle(cornerRadius: 18).strokeBorder(Color.red.opacity(0.7), lineWidth: 1)
                    }
                }
                .foregroundStyle(.white)
                Button { sendInput(text) } label: {
                    Image(systemName: queues ? "tray.and.arrow.down.fill" : "arrow.up.circle.fill")
                        .font(.system(size: queues ? 24 : 30))
                        .frame(width: 32, height: 32)
                }
                .disabled(uploading)
                .accessibilityLabel(uploading ? "图片上传中" : (queues ? "排队发送" : "发送"))
            }
            .padding(.horizontal, 8)
        }
        .padding(.vertical, 8)
        .background(Color(white: 0.08))
        .disabled(!enabled)
        .opacity(enabled ? 1 : 0.5)
        .photosPicker(isPresented: $pickingPhotos, selection: $picked, maxSelectionCount: 5, matching: .images)
        .onChange(of: picked) { _, items in
            guard !items.isEmpty else { return }
            picked = []
            Task {
                var images: [UIImage] = []
                for item in items {
                    if let data = try? await item.loadTransferable(type: Data.self), let image = UIImage(data: data) {
                        images.append(image)
                    }
                }
                attach(images)
            }
        }
        .fileImporter(isPresented: $pickingFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            if case .success(let urls) = result, !urls.isEmpty { attachFiles(urls) }
        }
        .fullScreenCover(isPresented: $takingPhoto) {
            CameraPicker { image in attach([image]) }
                .ignoresSafeArea()
        }
        .fullScreenCover(item: $previewing) { preview in
            ImagePreviewViewer(sources: preview.sources, start: preview.start)
        }
        .onAppear { canPasteImage = UIPasteboard.general.hasImages }
        .onReceive(NotificationCenter.default.publisher(for: UIPasteboard.changedNotification)) { _ in
            canPasteImage = UIPasteboard.general.hasImages
        }
        .onChange(of: text) { old, new in
            ComposerDraftStore.shared.setText(draftKey, new)
            textChanged(old: old, new: new)
            if SlashCommands.query(in: new) == nil { commandsDismissed = false }
            // 开始打普通文字：点开的面板让位
            if !new.isEmpty { browsingCommands = false }
        }
        .alert("执行 \(confirming?.name ?? "")？",
               isPresented: Binding(get: { confirming != nil }, set: { if !$0 { confirming = nil } }),
               presenting: confirming) { command in
            Button("执行", role: .destructive) { run(command) }
            Button("取消", role: .cancel) {}
        } message: { command in
            Text(command.hint)
        }
        // 识别中的文字实时写进输入框（接在开始录音前的内容后面）
        .onChange(of: voice.partial) { _, partial in
            if let base = voiceBase, !partial.isEmpty { text = VoiceDraft.live(partial, after: base) }
        }
        // 没识别出文字就结束：输入框恢复成开始前的样子
        .onChange(of: voice.phase) { _, phase in
            if phase == .idle, let base = voiceBase {
                voiceBase = nil
                text = base
            }
        }
        .onDisappear { voice.cancel() }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active { canPasteImage = UIPasteboard.general.hasImages } else { voice.cancel() }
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
    }

    /// 麦克风：点一下开始、再点结束；识别结果留在输入框里，确认后再点发送。
    private var micButton: some View {
        let recording = voice.phase == .recording
        let busy = voice.phase == .authorizing || voice.phase == .finishing
        return Button {
            if voice.phase == .idle { voiceBase = text }
            voice.toggle { final in
                let base = voiceBase ?? text
                voiceBase = nil
                text = VoiceDraft.live(final, after: base)
            }
        } label: {
            ZStack {
                if busy {
                    ProgressView().controlSize(.small).tint(.white)
                } else {
                    Image(systemName: recording ? "mic.fill" : "mic")
                        .font(.system(size: 17, weight: .medium))
                        .foregroundStyle(recording ? Color.red : Color.white.opacity(0.8))
                        .symbolEffect(.pulse, isActive: recording)
                }
            }
            .frame(width: 30, height: 30)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(recording ? "结束语音输入" : "语音输入")
        .accessibilityIdentifier("terminal-mic")
    }

    private var voicePlaceholder: String {
        switch voice.phase {
        case .authorizing: "正在请求麦克风权限…"
        case .finishing: "正在识别…"
        default: "正在听…再点麦克风结束"
        }
    }

    /// 「/」：打开 / 收起命令面板。面板贴在输入栏上方，不盖住终端和输入框。
    private var commandMenu: some View {
        Button {
            let open = !shownCommands.isEmpty
            browsingCommands = !open
            commandsDismissed = open && SlashCommands.query(in: text) != nil
        } label: {
            Image(systemName: shownCommands.isEmpty ? "slash.circle.fill" : "xmark.circle.fill")
                .font(.system(size: 28))
                .frame(width: 32, height: 32)
        }
        .accessibilityLabel(shownCommands.isEmpty ? "斜杠命令" : "收起斜杠命令")
        .accessibilityIdentifier("terminal-slash")
    }

    /// 面板里此刻的命令；空 = 不显示。
    private var shownCommands: [SlashCommands.Command] {
        if let query = SlashCommands.query(in: text), !commandsDismissed {
            return SlashCommands.matches(query, in: commands())
        }
        return browsingCommands ? commands() : []
    }

    private func pick(_ command: SlashCommands.Command) {
        if command.needsConfirm { confirming = command } else { run(command) }
    }

    /// 执行命令（`/model` 之类会弹选项菜单，再在上方按钮里选）。打了一半的 `/…` 清掉，其他草稿留着。
    private func run(_ command: SlashCommands.Command) {
        browsingCommands = false
        if SlashCommands.query(in: text) != nil { text = "" }
        runCommand(command.name)
    }

    /// 「＋」：从相册 / 拍照 / 剪贴板发图片给终端（对应桌面在终端里粘贴、拖入图片）。
    private var attachMenu: some View {
        Menu {
            Button("从相册选择", systemImage: "photo.on.rectangle") { pickingPhotos = true }
            if UIImagePickerController.isSourceTypeAvailable(.camera) {
                Button("拍照", systemImage: "camera") { takingPhoto = true }
            }
            Button("选择文件", systemImage: "doc.badge.plus") { pickingFiles = true }
            Button("粘贴剪贴板图片", systemImage: "doc.on.clipboard") {
                let images = UIPasteboard.general.images ?? []
                if !images.isEmpty { attach(images) }
            }
            .disabled(!canPasteImage)
            Button("换行", systemImage: "return") {
                insertingNewline = true
                text += "\n"
                focused = true
            }
        } label: {
            Image(systemName: "plus.circle.fill").font(.system(size: 28))
                .frame(width: 32, height: 32)
        }
        .accessibilityLabel("发送图片或文件")
    }

    private func keyCap(_ label: String, action: @escaping () -> Void) -> some View {
        Button(label, action: action)
            .font(.system(size: 14, weight: .medium).monospaced())
            .padding(.horizontal, 12)
            .frame(minWidth: 44, minHeight: 36)
            .background(Color.white.opacity(0.12), in: RoundedRectangle(cornerRadius: 8))
            .foregroundStyle(.white)
    }

    private func press(_ key: Key) {
        TerminalKeyFeedback.tap()
        if key.page != 0 {
            send(pageKeys(key.page > 0))
        } else if let arrow = key.arrow {
            let bytes = Array(((applicationCursor() ? "\u{1b}O" : "\u{1b}[") + String(arrow)).utf8)
            send(Self.string(consumeSticky([bytes])[0]))
        } else if let bytes = key.bytes {
            let modifier = sticky
            let out = Self.string(consumeSticky([Array(bytes.utf8)])[0])
            self.key(out, out == bytes ? key.label : (modifier?.symbol ?? "") + key.label)
        }
    }

    /// 「更多」面板 / 固定到按键栏的键：修饰键 = 锁定（回键盘敲字母）；其余按应用光标模式出字节，分段的停 35ms 再发下一段。
    private func pressExtra(_ key: ExtraKey) {
        TerminalKeyFeedback.tap()
        if case .modifier(let modifier) = key.action {
            sticky = sticky == modifier ? nil : modifier
            if sticky != nil { focused = true }
            return
        }
        let chunks = consumeSticky(ExtraKeyCatalog.chunks(key, applicationCursor: applicationCursor()))
        guard let first = chunks.first else { return }
        if chunks.count == 1 {
            self.key(Self.string(first), key.label)
            return
        }
        Task {
            for (index, chunk) in chunks.enumerated() {
                if index > 0 { try? await Task.sleep(for: .milliseconds(35)) }
                send(Self.string(chunk))
            }
        }
    }

    /// 锁定的修饰键作用到这次按键上并解锁。
    private func consumeSticky(_ chunks: [[UInt8]]) -> [[UInt8]] {
        guard let modifier = sticky else { return chunks }
        sticky = nil
        return modifier.apply(toKey: chunks)
    }

    /// 回车照旧是发送：多行输入框按回车会插入换行，这里认出来、去掉它再发。要换行用「＋ ▸ 换行」或粘贴多行。
    private func textChanged(old: String, new: String) {
        if insertingNewline {
            insertingNewline = false
        } else if voiceBase == nil, let value = TerminalPaste.textBeforeReturn(old: old, new: new) {
            text = value
            sendInput(value)
        } else {
            typedWhileSticky(old: old, new: new)
        }
    }

    /// 锁着修饰键时在输入框里敲了一个字符：不进输入框，直接发组合键（⌃C、⌥B…）。
    private func typedWhileSticky(old: String, new: String) {
        guard let modifier = sticky, voiceBase == nil, new.count == old.count + 1, new.hasPrefix(old),
              let character = new.last else { return }
        sticky = nil
        text = old
        TerminalKeyFeedback.tap()
        self.key(Self.string(modifier.apply(toTyped: character)), "\(modifier.symbol)\(character)")
    }

    private static func string(_ bytes: [UInt8]) -> String { String(decoding: bytes, as: UTF8.self) }

    private var uploading: Bool { attachments.contains(where: \.isUploading) }
    private var queues: Bool { busy || !online }

    private var placeholder: String {
        if !online { return lost ? "连接断了，正在重连，发出的稍后发送" : "正在连接，发出的会在连上后发送" }
        if busy { return "正在忙，发出的会排队" }
        return attachments.isEmpty ? "发送到终端" : "写点说明（可不写）"
    }

    private func sendInput(_ value: String) {
        guard !uploading else { return }
        // 录音中点发送：先收尾（已识别的文字留在输入框里），用户确认后再发
        if voice.isActive {
            voice.stop()
            return
        }
        text = ""
        submit(value)
    }

    /// 图片显示缩略图；文件显示图标 + 文件名。
    @ViewBuilder private func thumbnail(_ item: PendingAttachment) -> some View {
        if let name = item.fileName {
            VStack(spacing: 2) {
                Image(uiImage: item.thumbnail)
                Text(name)
                    .font(.system(size: 9))
                    .foregroundStyle(.white.opacity(0.8))
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .padding(.horizontal, 3)
            }
            .frame(width: 56, height: 56)
            .background(Color.white.opacity(0.12))
        } else {
            Image(uiImage: item.thumbnail).resizable().scaledToFill()
        }
    }

    /// 点缩略图：全屏看待发送的图片（多张可左右翻）。还没传完的用原始数据，传完的读草稿里留的原图，都没有时退回缩略图。
    private func preview(_ id: UUID) {
        let images = attachments.filter { $0.fileName == nil }
        guard let start = images.firstIndex(where: { $0.id == id }) else { return }
        let store = ComposerDraftStore.shared
        let sources: [ImagePreviewSource] = images.map { item in
            if case .image(let data) = item.upload { return .data(data) }
            if let data = store.blob(draftKey, item.id) { return .data(data) }
            return .image(item.thumbnail)
        }
        previewing = TerminalImagePreview(sources: sources, start: start)
    }

    /// 待发送图片：缩略图 + 右上角 ×；上传中盖一层转圈；点缩略图看大图。
    private var attachmentStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(attachments) { item in
                    Button { preview(item.id) } label: {
                        thumbnail(item)
                            .frame(width: 56, height: 56)
                            .clipShape(RoundedRectangle(cornerRadius: 8))
                    }
                    .buttonStyle(.plain)
                    // 文件附件没有大图可看：preview 里只收图片，点了不响应
                    .accessibilityLabel(item.fileName ?? "图片，点按放大")
                    .overlay {
                        if item.failed {
                            Button { retry(item.id) } label: {
                                ZStack {
                                    Color.black.opacity(0.55)
                                    Label("重试", systemImage: "arrow.clockwise")
                                        .labelStyle(.iconOnly)
                                        .font(.system(size: 18, weight: .semibold))
                                        .foregroundStyle(.orange)
                                }
                                .clipShape(RoundedRectangle(cornerRadius: 8))
                            }
                            .accessibilityLabel("上传失败，点按重试")
                        } else if item.path == nil {
                            ZStack {
                                Color.black.opacity(0.45)
                                ProgressView().tint(.white)
                            }
                            .clipShape(RoundedRectangle(cornerRadius: 8))
                            // 上传中也能点开看大图
                            .allowsHitTesting(false)
                        }
                    }
                    .overlay(alignment: .topTrailing) {
                        Button { remove(item.id) } label: {
                            Image(systemName: "xmark.circle.fill")
                                .font(.system(size: 20))
                                .symbolRenderingMode(.palette)
                                .foregroundStyle(.white, .black.opacity(0.7))
                        }
                        .offset(x: 6, y: -6)
                        .accessibilityLabel(item.fileName == nil ? "去掉这张图片" : "去掉这个文件")
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 6)
        }
    }
}

/// 「选择文本」：全文放进只读 UITextView，系统的拖选 / 放大镜 / 复制都可用；打开时定位到长按的那一行。
struct ReflowSelectSheet: View {
    let lines: [String]
    let anchor: Int
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            SelectableText(text: lines.joined(separator: "\n"),
                           anchor: lines.prefix(min(anchor, lines.count)).reduce(0) { $0 + ($1 as NSString).length + 1 })
                .ignoresSafeArea(edges: .bottom)
                .navigationTitle("选择文本")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .topBarLeading) {
                        Button("复制全部") {
                            UIPasteboard.general.string = lines.joined(separator: "\n")
                            dismiss()
                        }
                    }
                    ToolbarItem(placement: .topBarTrailing) { Button("完成") { dismiss() } }
                }
        }
        .preferredColorScheme(.dark)
    }
}

private struct SelectableText: UIViewRepresentable {
    let text: String
    /// 打开时滚到的 UTF-16 偏移。
    let anchor: Int

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView()
        view.isEditable = false
        view.isSelectable = true
        view.backgroundColor = .black
        view.textColor = UIColor(white: 0.9, alpha: 1)
        view.font = TerminalCellMetrics.font(TerminalFontLimits.comfortable)
        view.textContainerInset = UIEdgeInsets(top: 8, left: 6, bottom: 24, right: 6)
        view.text = text
        let offset = min(anchor, (text as NSString).length)
        DispatchQueue.main.async {
            view.layoutIfNeeded()
            view.scrollRangeToVisible(NSRange(location: offset, length: 0))
        }
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {}
}

/// 系统相机（拍完即回传）。
private struct CameraPicker: UIViewControllerRepresentable {
    let onImage: (UIImage) -> Void
    @Environment(\.dismiss) private var dismiss

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_ controller: UIImagePickerController, context: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        let parent: CameraPicker
        init(_ parent: CameraPicker) { self.parent = parent }

        func imagePickerController(_ picker: UIImagePickerController,
                                   didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
            if let image = info[.originalImage] as? UIImage { parent.onImage(image) }
            parent.dismiss()
        }

        func imagePickerControllerDidCancel(_ picker: UIImagePickerController) { parent.dismiss() }
    }
}

/// 斜杠命令面板：一行一条，最多露出四行半（看得出还能往下划），常用的在最上面。
private struct SlashCommandPanel: View {
    let commands: [SlashCommands.Command]
    let pick: (SlashCommands.Command) -> Void
    private static let rowHeight: CGFloat = 44

    var body: some View {
        ScrollView {
            LazyVStack(spacing: 0) {
                ForEach(commands) { command in
                    Button { pick(command) } label: {
                        HStack(spacing: 12) {
                            Text(command.name)
                                .font(.system(size: 15, weight: .medium).monospaced())
                                .foregroundStyle(.white)
                            Spacer(minLength: 8)
                            Text(command.hint)
                                .font(.footnote)
                                .foregroundStyle(.white.opacity(0.6))
                        }
                        .lineLimit(1)
                        .padding(.horizontal, 14)
                        .frame(height: Self.rowHeight)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("slash-\(command.name.dropFirst())")
                }
            }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(height: min(CGFloat(commands.count), 4.5) * Self.rowHeight)
        .background(Color.white.opacity(0.08), in: RoundedRectangle(cornerRadius: 12))
        .clipShape(RoundedRectangle(cornerRadius: 12))
        .padding(.horizontal, 8)
    }
}

/// 屏幕底部的选项菜单改成原生按钮：点哪项就从当前光标挪过去再回车；「取消」= esc。
private struct TerminalMenuCard: View {
    let menu: TerminalMenu
    let enabled: Bool
    let select: (Int) -> Void
    let cancel: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline) {
                Text(menu.title.isEmpty ? "请选择" : menu.title)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.white)
                    .lineLimit(3)
                Spacer(minLength: 8)
                Button("取消", action: cancel)
                    .font(.subheadline)
                    .accessibilityHint("相当于按 esc")
            }
            // 项少时按内容高度；多于 4 项才放进可滚动区域（最多 260pt），不占一大块空白
            if menu.options.count > 4 {
                ScrollView { optionList }
                    .frame(maxHeight: 260)
            } else {
                optionList
            }
        }
        .padding(12)
        .background(Color(white: 0.12))
        .disabled(!enabled)
        .opacity(enabled ? 1 : 0.5)
    }

    private var optionList: some View {
        VStack(spacing: 6) {
            ForEach(Array(menu.options.enumerated()), id: \.element.id) { index, option in
                Button { select(index) } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text("\(option.number)")
                            .font(.subheadline.monospacedDigit().weight(.semibold))
                            .foregroundStyle(.secondary)
                        Text(option.label)
                            .font(.subheadline)
                            .foregroundStyle(.white)
                            .multilineTextAlignment(.leading)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        if index == menu.selected {
                            Image(systemName: "chevron.left").font(.caption.weight(.bold))
                                .foregroundStyle(Color.accentColor)
                                .accessibilityLabel("当前光标")
                        }
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 10)
                    .frame(minHeight: 44)
                    .background(index == menu.selected ? Color.accentColor.opacity(0.22) : Color.white.opacity(0.08),
                                in: RoundedRectangle(cornerRadius: 10))
                }
                .buttonStyle(.plain)
            }
        }
    }
}

/// 列表最上面：历史没拉全时「加载更早的输出」，拉取中转圈，拉全后提示「已经是最早」。
private final class HistoryHeader: UIView {
    var onTap: (() -> Void)?
    /// 点「加载更早的对话」（划到顶也会自动触发）。
    var onLoadTranscript: (() -> Void)?
    /// 对话记录的加载状态；可用时顶部显示它，不可用时退回终端输出的「加载更早的输出」。
    var transcript: TranscriptPager.Status? {
        didSet { if transcript != oldValue { render() } }
    }
    var state: TerminalSession.HistoryState = .partial {
        didSet { if state != oldValue { render() } }
    }
    /// 全屏程序（备用屏幕）：终端里只有当前一屏，「最早内容」的说法不成立。
    var fullScreen = false {
        didSet { if fullScreen != oldValue { render() } }
    }
    private let button = UIButton(type: .system)
    private let spinner = UIActivityIndicatorView(style: .medium)

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .black
        var config = UIButton.Configuration.gray()
        config.cornerStyle = .capsule
        config.baseForegroundColor = .white
        config.image = UIImage(systemName: "arrow.up.to.line")
        config.imagePadding = 6
        config.titleLineBreakMode = .byTruncatingTail
        config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attributes in
            var next = attributes
            next.font = UIFont.systemFont(ofSize: 13, weight: .medium)
            return next
        }
        config.titleAlignment = .center
        config.subtitleLineBreakMode = .byTruncatingTail
        config.subtitleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attributes in
            var next = attributes
            next.font = UIFont.systemFont(ofSize: 11)
            next.foregroundColor = UIColor(white: 0.7, alpha: 1)
            return next
        }
        button.configuration = config
        button.addAction(UIAction { [weak self] _ in
            guard let self else { return }
            if self.transcript?.actionable == true { self.onLoadTranscript?() } else if !self.fullScreen { self.onTap?() }
        }, for: .touchUpInside)
        spinner.color = .lightGray
        for view in [button, spinner] as [UIView] {
            view.translatesAutoresizingMaskIntoConstraints = false
            addSubview(view)
            NSLayoutConstraint.activate([
                view.centerXAnchor.constraint(equalTo: centerXAnchor),
                view.centerYAnchor.constraint(equalTo: centerYAnchor),
            ])
        }
        // 文字长时不超出屏幕：左右至少留 12pt，超出截断
        NSLayoutConstraint.activate([
            button.leadingAnchor.constraint(greaterThanOrEqualTo: leadingAnchor, constant: 12),
            button.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -12),
        ])
        render()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    private func show(title: String, subtitle: String? = nil, image: String? = nil, enabled: Bool) {
        spinner.stopAnimating()
        button.isHidden = false
        button.isEnabled = enabled
        button.configuration?.image = image.flatMap { UIImage(systemName: $0) }
        button.configuration?.title = title
        button.configuration?.subtitle = subtitle
    }

    private func showSpinner() {
        button.isHidden = true
        spinner.startAnimating()
    }

    private func render() {
        switch transcript {
        case .idle?, .more?:
            show(title: "下拉加载更早的对话", image: "arrow.up.to.line", enabled: true)
            return
        case .loading?:
            showSpinner()
            return
        case .end?:
            show(title: "对话从这里开始", enabled: false)
            return
        case .failed(let reason)?:
            // 失败要看得见：原因写在胶囊上，点一下重试
            show(title: "没加载到更早的对话 · 点此重试", subtitle: reason, image: "arrow.clockwise", enabled: true)
            return
        case .unavailable(let reason)? where fullScreen:
            show(title: "全屏程序只显示当前一屏", subtitle: reason, enabled: false)
            return
        default:
            break
        }
        // 对话记录不可用：退回终端输出的「加载更早的输出」，原因作副标题
        var reason: String?
        if case .unavailable(let text)? = transcript { reason = text }
        if fullScreen {
            show(title: "全屏程序只显示当前一屏", subtitle: reason, enabled: false)
            return
        }
        switch state {
        case .partial:
            show(title: "加载更早的输出", subtitle: reason, image: "arrow.up.to.line", enabled: true)
        case .loading:
            showSpinner()
        case .complete:
            show(title: "已经是电脑上保留的最早内容", subtitle: reason, enabled: false)
        }
    }
}
