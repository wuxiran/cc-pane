import SwiftUI
import UIKit

/// 阅读排版：按手机宽度折行的终端内容列表 + 底部输入栏。PTY 尺寸完全不动（电脑端看到的不受影响）。
struct ReflowTerminalView: View {
    let session: TerminalSession
    let buffer: ReflowBuffer

    var body: some View {
        VStack(spacing: 0) {
            ReflowList(session: session, buffer: buffer)
            if session.canWrite {
                ReflowInputBar(enabled: session.isInteractive) { text in
                    session.send(text)
                } applicationCursor: {
                    buffer.applicationCursor
                }
            }
        }
        .background(Color.black)
    }
}

/// UITableView 承载逻辑行：原生滚动（120Hz），只重配内容变了的行；在底部时新输出自动跟到底。
private struct ReflowList: UIViewRepresentable {
    let session: TerminalSession
    let buffer: ReflowBuffer

    func makeUIView(context: Context) -> ReflowTableView {
        let view = ReflowTableView()
        session.sink = buffer
        buffer.onUpdate = { [weak view] lines in view?.apply(lines) }
        view.apply(buffer.lines)
        return view
    }

    func updateUIView(_ view: ReflowTableView, context: Context) {}
}

@MainActor
final class ReflowTableView: UIView, UITableViewDelegate, UITableViewDataSource {
    private let table = UITableView(frame: .zero, style: .plain)
    private var lines: [ReflowLine] = []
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
        addSubview(table)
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

    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { lines.count }

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: ReflowCell.id, for: indexPath) as! ReflowCell
        cell.configure(lines[indexPath.row])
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
                var deletes = (0..<drop).map { IndexPath(row: $0, section: 0) }
                deletes += (drop + common..<old.count).map { IndexPath(row: $0, section: 0) }
                if !deletes.isEmpty { table.deleteRows(at: deletes, with: .none) }
                if inserted > 0 {
                    table.insertRows(at: (common..<next.count).map { IndexPath(row: $0, section: 0) }, with: .none)
                }
                if !changed.isEmpty {
                    table.reconfigureRows(at: changed.map { IndexPath(row: $0 + drop, section: 0) })
                }
            }
        }
        if stick { scrollToBottom() }
    }

    private func scrollToBottom() {
        let rows = table.numberOfRows(inSection: 0)
        guard rows > 0 else { return }
        table.scrollToRow(at: IndexPath(row: rows - 1, section: 0), at: .bottom, animated: false)
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        // 只认用户手势带来的滚动；程序滚到底不改判定
        guard scrollView.isTracking || scrollView.isDecelerating else { return }
        let bottom = scrollView.contentSize.height + scrollView.adjustedContentInset.bottom - scrollView.bounds.height
        followsBottom = scrollView.contentOffset.y >= bottom - 24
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
        label.lineBreakMode = line.isRule ? .byClipping : .byCharWrapping
    }
}

/// 底部输入栏：常用控制键一排 + 文本框（回车发送并按 Enter）。
private struct ReflowInputBar: View {
    let enabled: Bool
    let send: (String) -> Void
    let applicationCursor: () -> Bool
    @State private var text = ""
    @FocusState private var focused: Bool

    private struct Key: Identifiable {
        var label: String
        var bytes: String?
        var arrow: Character?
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
        Key(label: "⏎", bytes: "\r"),
        Key(label: "⌃O", bytes: "\u{0f}"),
        Key(label: "⌃R", bytes: "\u{12}"),
    ]

    var body: some View {
        VStack(spacing: 6) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(keys) { key in
                        Button(key.label) { press(key) }
                            .font(.system(size: 14, weight: .medium).monospaced())
                            .padding(.horizontal, 12)
                            .frame(minWidth: 44, minHeight: 36)
                            .background(Color.white.opacity(0.12), in: RoundedRectangle(cornerRadius: 8))
                            .foregroundStyle(.white)
                    }
                }
                .padding(.horizontal, 8)
            }
            HStack(spacing: 8) {
                TextField("发送到终端", text: $text)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .focused($focused)
                    .submitLabel(.send)
                    .onSubmit(submit)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(Color.white.opacity(0.1), in: RoundedRectangle(cornerRadius: 18))
                    .foregroundStyle(.white)
                Button(action: submit) {
                    Image(systemName: "arrow.up.circle.fill").font(.system(size: 30))
                }
                .accessibilityLabel("发送")
            }
            .padding(.horizontal, 8)
        }
        .padding(.vertical, 8)
        .background(Color(white: 0.08))
        .disabled(!enabled)
        .opacity(enabled ? 1 : 0.5)
    }

    private func press(_ key: Key) {
        if let arrow = key.arrow {
            send((applicationCursor() ? "\u{1b}O" : "\u{1b}[") + String(arrow))
        } else if let bytes = key.bytes {
            send(bytes)
        }
    }

    /// 先发文字，稍后再发回车：一起发时部分 TUI 会把回车当作粘贴内容里的换行。
    private func submit() {
        let value = text
        text = ""
        if !value.isEmpty { send(value) }
        Task {
            if !value.isEmpty { try? await Task.sleep(for: .milliseconds(40)) }
            send("\r")
        }
    }
}
