import SwiftTerm
import UIKit

/// 终端页的显示方式（设置 → 终端，终端页菜单也能切）。
///
/// 共享 PTY 只有一个尺寸，由电脑端决定。「阅读排版」在手机里跑一个不显示的终端按电脑网格解析输出，
/// 再把每条逻辑行按手机宽度重新折行，用原生列表显示：手机、电脑各按自己的宽度看，互不影响。
/// 「终端原样」是原来的 SwiftTerm 画面（按电脑网格缩字号 / 横向拖动）。
enum TerminalDisplayMode: String, CaseIterable, Identifiable, Sendable {
    case reflow
    case terminal

    static let key = "terminal.displayMode"
    var id: String { rawValue }

    var label: String {
        switch self {
        case .reflow: "阅读排版（按手机宽度折行）"
        case .terminal: "终端原样"
        }
    }

    /// iPhone 默认阅读排版；iPad 窗格通常放得下电脑网格，默认终端原样。
    static var current: TerminalDisplayMode {
        UserDefaults.standard.string(forKey: key).flatMap(TerminalDisplayMode.init(rawValue:))
            ?? (BuildTarget.isPad ? .terminal : .reflow)
    }
}

/// 一条逻辑行（电脑端因列宽软折出的多行已拼回一行）。
struct ReflowLine: Equatable {
    /// 逻辑行首个物理行在整个缓冲区（含回滚）里的绝对行号：回滚区里的行号不变，列表据此复用行。
    var id: Int
    var text: NSAttributedString
    /// 整行只有框线字符（分隔线 / 输入框上下边）：只显示一行、超出裁掉，不折成好几行横线。
    var isRule: Bool

    static func == (a: ReflowLine, b: ReflowLine) -> Bool {
        // 缓存命中时是同一个对象，先比身份，免得每轮逐字比较几千行
        a.id == b.id && a.isRule == b.isRule && (a.text === b.text || a.text.isEqual(to: b.text))
    }
}

/// 阅读排版的数据端：接 `TerminalSession` 的输出（与 SwiftTerm 视图同一个 `TerminalSink` 协议），
/// 用无界面的 SwiftTerm `Terminal` 按 PTY 网格解析，节流后把缓冲区（回滚 + 屏幕）转成逻辑行交给列表。
@MainActor
final class ReflowBuffer: TerminalSink {
    /// 新的一版逻辑行（节流后回调，主线程）。
    var onUpdate: (([ReflowLine]) -> Void)?
    private(set) var lines: [ReflowLine] = []

    private var terminal: Terminal
    private var delegate = HeadlessDelegate()
    /// 画面已同步到的位置（缓存续接用，见 `TerminalSink.resumePoint`）。
    /// 预加载在后台重建期间为 nil：那时屏上的旧画面停在旧位置、重建完成后会跳到预加载的位置，
    /// 两者都不能拿来要增量（按旧位置要的增量会在新画面上重复写一遍，Claude 的差量重绘随之错乱）。
    var resumePoint: TerminalResumePoint? { preloading == nil ? syncedPoint : nil }
    private var syncedPoint: TerminalResumePoint?
    /// 正在进行的预加载：世代 + 建好后生效的同步位置。
    private var preloading: (generation: Int, point: TerminalResumePoint?)?
    /// 后台重建期间到达的输入：重建完成后在新终端上重放一遍。nil = 没在重建。
    private var rebaseQueue: [Pending]?
    private var rebaseGeneration = 0
    /// 是否正在后台补全 / 重建（界面可显示「加载更早的输出…」）。
    var isRebasing: Bool { rebaseQueue != nil }
    /// 重建状态变化（界面提示用）。
    var onRebasingChanged: ((Bool) -> Void)?
    /// 屏幕底部认出的编号选项菜单（`/model`、权限确认等）；没有为 nil。
    private(set) var menu: TerminalMenu?
    var onMenuChange: ((TerminalMenu?) -> Void)?

    private enum Pending {
        case write(String)
        case resize(TerminalGeometry)
    }
    private var pending = false
    private var cache: [ObjectIdentifier: (generation: UInt64, cell: PhysicalLine)] = [:]
    /// 已整条滚进回滚区的逻辑行：回滚区的内容不会再变，之后每轮只处理屏幕区域和新滚出来的行。
    private var stable: [ReflowLine] = []
    /// `stable` 之后的第一行（绝对行号）：每轮从这里往下扫。
    private var stableEnd = 0
    /// 屏幕区域的逻辑行缓存：组成它的物理行（身份 + 版本）都没变就复用上一轮的结果。
    private var logicalCache: [Int: (signature: [LineStamp], line: ReflowLine)] = [:]
    /// 上一轮重建里实际重新转换的逻辑行数（测试核对增量是否生效）。
    private(set) var lastRebuildConverted = 0
    private let style: ReflowStyle

    nonisolated static let scrollback = 3000
    /// 用户点「加载更早的输出」后放大到的回滚行数。
    nonisolated static let expandedScrollback = 20_000
    /// 本画面的回滚上限（默认 3000；加载全部历史时放大）。
    var scrollbackLimit = ReflowBuffer.scrollback
    /// 输出节流间隔：大量输出时最多每 80ms 重建一次。
    static let throttle: Duration = .milliseconds(80)

    init(style: ReflowStyle = ReflowStyle()) {
        self.style = style
        terminal = Self.makeTerminal(geometry: nil, delegate: delegate, scrollback: Self.scrollback)
    }

    /// 当前是否开着光标键应用模式（DECCKM）：方向键要发 `ESC O x` 而不是 `ESC [ x`。
    var applicationCursor: Bool { terminal.applicationCursor }

    /// 正在跑全屏程序（备用屏幕，如新版 Claude Code 的全屏模式）：终端里只有当前一屏，没有回滚历史，
    /// 更早的内容要在程序自己的界面里往上翻。
    var isFullScreenApp: Bool { terminal.isCurrentBufferAlternate }

    /// 翻一页的按键：程序开了鼠标上报（全屏 TUI 靠滚轮滚动）时发 SGR 滚轮事件，否则发 PgUp / PgDn。
    func pageKeys(up: Bool) -> String {
        guard terminal.mouseMode != .off else { return up ? "\u{1b}[5~" : "\u{1b}[6~" }
        let wheel = up ? 64 : 65
        let row = max(1, terminal.rows / 2), col = max(1, terminal.cols / 2)
        return String(repeating: "\u{1b}[<\(wheel);\(col);\(row)M", count: TerminalPaging.wheelStepsPerPage)
    }

    /// 程序是否开了括号粘贴（Claude / Codex 会开）：粘贴图片路径时要包上 `ESC[200~ … ESC[201~`。
    var bracketedPaste: Bool { terminal.bracketedPasteMode }

    // MARK: TerminalSink

    func reset(geometry: TerminalGeometry?) {
        cancelRebase()
        terminal = Self.makeTerminal(geometry: geometry, delegate: delegate, scrollback: scrollbackLimit)
        invalidate()
        rebuildNow()
    }

    var loadsProgressively: Bool { true }

    func noteSynced(_ point: TerminalResumePoint?) { syncedPoint = point }

    /// 后台按快照建一个新终端（主线程照常显示 / 接收输出，期间的输入记下来），建好后换上并补齐。
    func rebase(_ plan: TerminalReplayPlan.Input, then tail: String) {
        rebase(plan, then: tail, isPreload: false, point: nil, completion: nil)
    }

    /// 预加载：没打开过的会话在后台建好画面，记下同步位置，打开时只要增量。
    /// 期间被会话接管（reset / rebase / 实时写入）就作废：建好的画面和 `point` 都不用。
    func preload(_ plan: TerminalReplayPlan.Input, at point: TerminalResumePoint?) async {
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            rebase(plan, then: "", isPreload: true, point: point) { done.resume() }
        }
    }

    private func rebase(_ plan: TerminalReplayPlan.Input, then tail: String, isPreload: Bool,
                        point: TerminalResumePoint?, completion: (() -> Void)?) {
        rebaseGeneration += 1
        let generation = rebaseGeneration
        preloading = isPreload ? (generation, point) : nil
        let wasRebasing = rebaseQueue != nil
        rebaseQueue = []
        if !wasRebasing { onRebasingChanged?(true) }
        let initial = TerminalReplayPlan.initialGeometry(plan)
        let steps = TerminalReplayPlan.steps(plan)
        let scrollback = scrollbackLimit
        let build = Task.detached(priority: .userInitiated) {
            HeadlessTerminalBuilder.build(initial: initial, steps: steps, tail: tail, scrollback: scrollback)
        }
        Task { [weak self] in
            let built = await build.value
            self?.finishRebase(built, generation: generation)
            completion?()
        }
    }

    private func finishRebase(_ built: HeadlessTerminalBuilder.Built, generation: Int) {
        guard generation == rebaseGeneration, let queued = rebaseQueue else { return }
        if let preload = preloading, preload.generation == generation {
            if let point = preload.point { syncedPoint = point }
            preloading = nil
        }
        for item in queued {
            switch item {
            case .write(let text): built.terminal.feed(text: text)
            case .resize(let g): built.terminal.resize(cols: max(2, g.cols), rows: max(1, g.rows))
            }
        }
        terminal = built.terminal
        delegate = built.delegate
        rebaseQueue = nil
        invalidate()
        rebuildNow()
        onRebasingChanged?(false)
    }

    private func cancelRebase() {
        preloading = nil
        guard rebaseQueue != nil else { return }
        rebaseGeneration += 1
        rebaseQueue = nil
        onRebasingChanged?(false)
    }

    func resize(geometry: TerminalGeometry) {
        rebaseQueue?.append(.resize(geometry))
        guard geometry.cols != terminal.cols || geometry.rows != terminal.rows else { return }
        terminal.resize(cols: max(2, geometry.cols), rows: max(1, geometry.rows))
        // 换列宽时回滚区也会被重新折行：全部重来
        invalidate()
        scheduleRebuild()
    }

    func write(_ text: String) {
        // 预加载期间的写入接的是屏上旧画面的流位置，而预加载建的是另一个位置的画面：
        // 不能排队重放到新画面上（会重复 / 错位），作废预加载，留旧画面继续接
        if preloading != nil { cancelRebase() }
        rebaseQueue?.append(.write(text))
        terminal.feed(text: text)
        scheduleRebuild()
    }

    // MARK: 重建

    private func invalidate() {
        cache.removeAll()
        logicalCache.removeAll()
        stable.removeAll()
        stableEnd = 0
    }

    private func scheduleRebuild() {
        guard !pending else { return }
        pending = true
        Task { [weak self] in
            try? await Task.sleep(for: Self.throttle)
            guard let self else { return }
            self.pending = false
            self.rebuildNow()
        }
    }

    /// 立即按当前缓冲区重建逻辑行（测试也直接调它）。
    func rebuildNow() {
        let next = buildLines()
        let detected = TerminalMenu.detect(screen: screenText())
        if detected != menu {
            menu = detected
            onMenuChange?(detected)
        }
        guard next != lines else { return }
        lines = next
        onUpdate?(next)
    }

    /// 当前屏幕（不含回滚）每一行的纯文本，自上而下。
    func screenText() -> [String] {
        (0..<terminal.rows).map { row in
            terminal.getLine(row: row)?.translateToString(trimRight: true) ?? ""
        }
    }

    private func buildLines() -> [ReflowLine] {
        let top = terminal.buffer.totalLinesTrimmed
        // 回滚区满了以后最老的行被裁掉：稳定区里跟着丢掉
        var drop = 0
        while drop < stable.count && stable[drop].id < top { drop += 1 }
        if drop > 0 { stable.removeFirst(drop) }
        if stableEnd < top { stable.removeAll(); stableEnd = top }

        var physical: [(row: Int, line: BufferLine)] = []
        var row = stableEnd
        while let line = terminal.getScrollInvariantLine(row: row) {
            physical.append((row, line))
            row += 1
        }
        let screenTop = row - terminal.rows
        lastRebuildConverted = 0
        var tail: [(line: ReflowLine, end: Int)] = []
        var nextLogical: [Int: (signature: [LineStamp], line: ReflowLine)] = [:]
        var index = 0
        while index < physical.count {
            let start = physical[index]
            var end = index + 1
            while end < physical.count && physical[end].line.isWrapped { end += 1 }
            let signature = physical[index..<end].map { LineStamp(id: ObjectIdentifier($0.line), generation: $0.line.generation) }
            let endRow = start.row + (end - index)
            if let hit = logicalCache[start.row], hit.signature == signature {
                tail.append((hit.line, endRow))
                nextLogical[start.row] = hit
                index = end
                continue
            }
            lastRebuildConverted += 1
            let text = NSMutableAttributedString()
            var plain = ""
            for cursor in index..<end {
                let line = physical[cursor].line
                // 后面还接着软折行：本行要按整列宽拼（行尾空格是内容的一部分）
                let continues = cursor + 1 < end
                let converted = convert(line, fullWidth: continues)
                text.append(converted.text)
                plain += converted.plain
            }
            index = end
            let cleaned = ReflowText.dropTrailingBorder(text, plain: plain)
            let line = ReflowLine(id: start.row, text: cleaned.text, isRule: ReflowText.isRule(cleaned.plain))
            tail.append((line, endRow))
            nextLogical[start.row] = (signature, line)
        }
        // 整条都在屏幕上方的逻辑行转入稳定区，下轮不再扫
        var promoted = 0
        while promoted < tail.count && tail[promoted].end <= screenTop {
            // 连续空行只留一行、开头的空行不留：清屏 / 重绘会在回滚里留下成片空行，往上翻全是黑的
            let line = tail[promoted].line
            if line.text.length > 0 || (stable.last.map { $0.text.length > 0 } ?? false) {
                stable.append(line)
            }
            stableEnd = tail[promoted].end
            nextLogical[tail[promoted].line.id] = nil
            promoted += 1
        }
        logicalCache = nextLogical
        // 物理行缓存只需覆盖本轮扫过的行；积多了再清，免得每轮都建新表
        if cache.count > 8 * max(physical.count, 64) {
            let keep = Set(physical.map { ObjectIdentifier($0.line) })
            cache = cache.filter { keep.contains($0.key) }
        }
        var screen: [ReflowLine] = []
        var previousBlank = stable.last.map { $0.text.length == 0 } ?? true
        for item in tail[promoted...] {
            let blank = item.line.text.length == 0
            if blank && previousBlank { continue }
            screen.append(item.line)
            previousBlank = blank
        }
        // 屏幕底部光标以下的空行不显示
        while let last = screen.last, last.text.length == 0 { screen.removeLast() }
        return stable + screen
    }

    private struct LineStamp: Equatable {
        var id: ObjectIdentifier
        var generation: UInt64
    }

    private struct PhysicalLine {
        var text: NSAttributedString
        var plain: String
        var fullWidth: Bool
    }

    private func convert(_ line: BufferLine, fullWidth: Bool) -> PhysicalLine {
        let key = ObjectIdentifier(line)
        if let hit = cache[key], hit.generation == line.generation, hit.cell.fullWidth == fullWidth {
            return hit.cell
        }
        let cols = min(line.count, terminal.cols)
        var end = 0
        if fullWidth {
            end = cols
        } else {
            for col in stride(from: cols - 1, through: 0, by: -1) where line.hasContent(index: col) {
                let ch = line[col].getCharacter()
                if ch != " " && ch != "\u{0}" { end = col + 1; break }
            }
        }
        let text = NSMutableAttributedString()
        var plain = ""
        var run = ""
        var runAttr: Attribute?
        func flush() {
            guard let attr = runAttr, !run.isEmpty else { return }
            text.append(NSAttributedString(string: run, attributes: style.attributes(attr)))
            run = ""
        }
        for col in 0..<end {
            if line.getWidth(index: col) == 0 { continue } // 宽字符的后半格
            let cell = line[col]
            var ch = cell.getCharacter()
            if ch == "\u{0}" { ch = " " }
            if cell.attribute != runAttr {
                flush()
                runAttr = cell.attribute
            }
            run.append(ch)
            plain.append(ch)
        }
        flush()
        let result = PhysicalLine(text: text, plain: plain, fullWidth: fullWidth)
        cache[key] = (line.generation, result)
        return result
    }

    private static func makeTerminal(geometry: TerminalGeometry?, delegate: HeadlessDelegate, scrollback: Int) -> Terminal {
        var options = TerminalOptions.default
        options.cols = max(2, geometry?.cols ?? 80)
        options.rows = max(1, geometry?.rows ?? 24)
        options.scrollback = scrollback
        return Terminal(delegate: delegate, options: options)
    }
}

/// 无界面终端的委托：查询应答（DA / DSR 等）由电脑端真终端回，这里一律丢弃。
final class HeadlessDelegate: TerminalDelegate {
    func send(source: Terminal, data: ArraySlice<UInt8>) {}
}

/// 在后台线程上把快照喂进一个全新的无界面终端（几十万字符的解析不占主线程）。
/// 终端对象只在这一个任务里被访问，建好后整体交给主线程，之后只在主线程上用。
enum HeadlessTerminalBuilder {
    final class Built: @unchecked Sendable {
        let terminal: Terminal
        let delegate: HeadlessDelegate
        init(terminal: Terminal, delegate: HeadlessDelegate) {
            self.terminal = terminal
            self.delegate = delegate
        }
    }

    static func build(initial: TerminalGeometry?, steps: [TerminalReplayStep], tail: String,
                      scrollback: Int = ReflowBuffer.scrollback) -> Built {
        let delegate = HeadlessDelegate()
        var options = TerminalOptions.default
        options.cols = max(2, initial?.cols ?? 80)
        options.rows = max(1, initial?.rows ?? 24)
        options.scrollback = scrollback
        let terminal = Terminal(delegate: delegate, options: options)
        for step in steps {
            switch step {
            case .resize(let g): terminal.resize(cols: max(2, g.cols), rows: max(1, g.rows))
            case .write(let text): terminal.feed(text: text)
            }
        }
        if !tail.isEmpty { terminal.feed(text: tail) }
        return Built(terminal: terminal, delegate: delegate)
    }
}

/// 阅读排版画面缓存：按会话留住已解析好的画面（最近用过的若干个），再次打开时立刻显示，只补增量。
@MainActor
final class ReflowCache {
    static let shared = ReflowCache()
    /// 每个画面约几 MB（3000 行回滚），留最近 10 个。
    static let capacity = 10

    private var entries: [String: ReflowBuffer] = [:]
    private var order: [String] = []

    func buffer(for sessionId: String) -> ReflowBuffer {
        touch(sessionId)
        if let hit = entries[sessionId] { return hit }
        let buffer = ReflowBuffer()
        entries[sessionId] = buffer
        evict()
        return buffer
    }

    func cached(_ sessionId: String) -> ReflowBuffer? { entries[sessionId] }

    private func touch(_ id: String) {
        order.removeAll { $0 == id }
        order.append(id)
    }

    private func evict() {
        while order.count > Self.capacity {
            let old = order.removeFirst()
            entries[old] = nil
        }
    }
}

/// 文本层面的小规则（纯函数，便于测试）。
enum ReflowText {
    static let ruleCharacters: Set<Character> = Set("─━═╌╍┄┅┈┉-_=~│┃║╭╮╰╯┌┐└┘├┤┬┴┼╔╗╚╝╠╣╦╩╬▔▁ ")

    /// 靠列对齐的行（表格、框线、两列以上用空白隔开的输出）。行首的缩进和边框不算：
    /// Claude 的确认框每行都以 `│` 开头，里面是正文。
    static func isColumnar(_ plain: String) -> Bool {
        let body = plain.trimmingCharacters(in: CharacterSet(charactersIn: " \u{a0}│┃║|"))
        return body.contains("   ") || body.unicodeScalars.contains { (0x2500...0x257F).contains($0.value) }
    }

    /// 至少 8 个非空字符且全是框线字符。
    static func isRule(_ plain: String) -> Bool {
        var count = 0
        for ch in plain where ch != " " {
            guard ruleCharacters.contains(ch) else { return false }
            count += 1
        }
        return count >= 8
    }

    private static let borders: Set<Character> = ["│", "┃", "║", "|"]

    /// 「│ 内容          │」这类按电脑宽度画的右边框：去掉右边框及其前面的空格，免得折出几行空白。
    static func dropTrailingBorder(_ text: NSAttributedString, plain: String) -> (text: NSAttributedString, plain: String) {
        guard let last = plain.last, borders.contains(last), plain.count >= 2 else { return (text, plain) }
        var trimmed = plain.dropLast()
        while trimmed.last == " " { trimmed = trimmed.dropLast() }
        let keep = (String(trimmed) as NSString).length
        guard keep < text.length else { return (text, plain) }
        return (text.attributedSubstring(from: NSRange(location: 0, length: keep)), String(trimmed))
    }
}

/// 阅读排版的字体与配色：前景按 xterm 256 色，背景只保留非默认色（反显 / 高亮块）。
struct ReflowStyle {
    var fontSize: CGFloat = TerminalFontLimits.comfortable
    var defaultForeground = UIColor(white: 0.9, alpha: 1)
    var defaultBackground = UIColor.black

    func attributes(_ attr: Attribute) -> [NSAttributedString.Key: Any] {
        var fg = color(attr.fg) ?? defaultForeground
        var bg = color(attr.bg)
        if attr.style.contains(.inverse) {
            let swapped = bg ?? defaultBackground
            bg = fg
            fg = swapped
        }
        if attr.style.contains(.dim) { fg = fg.withAlphaComponent(0.6) }
        if attr.style.contains(.invisible) { fg = .clear }
        let weight: UIFont.Weight = attr.style.contains(.bold) ? .bold : .regular
        var out: [NSAttributedString.Key: Any] = [
            .font: UIFont.monospacedSystemFont(ofSize: fontSize, weight: weight),
            .foregroundColor: fg,
        ]
        if let bg { out[.backgroundColor] = bg }
        if attr.style.contains(.underline) { out[.underlineStyle] = NSUnderlineStyle.single.rawValue }
        if attr.style.contains(.crossedOut) { out[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
        return out
    }

    private func color(_ c: Attribute.Color) -> UIColor? {
        switch c {
        case .defaultColor, .defaultInvertedColor: nil
        case .trueColor(let r, let g, let b): UIColor(red: CGFloat(r) / 255, green: CGFloat(g) / 255,
                                                      blue: CGFloat(b) / 255, alpha: 1)
        case .ansi256(let code): Self.xterm(code)
        }
    }

    private static let base16: [(Int, Int, Int)] = [
        (0, 0, 0), (205, 49, 49), (13, 188, 121), (229, 229, 16), (36, 114, 200), (188, 63, 188), (17, 168, 205), (229, 229, 229),
        (102, 102, 102), (241, 76, 76), (35, 209, 139), (245, 245, 67), (59, 142, 234), (214, 112, 214), (41, 184, 219), (255, 255, 255),
    ]

    static func xterm(_ code: UInt8) -> UIColor {
        let n = Int(code)
        let rgb: (Int, Int, Int)
        if n < 16 {
            rgb = base16[n]
        } else if n < 232 {
            let i = n - 16
            let steps = [0, 95, 135, 175, 215, 255]
            rgb = (steps[i / 36], steps[(i / 6) % 6], steps[i % 6])
        } else {
            let v = 8 + (n - 232) * 10
            rgb = (v, v, v)
        }
        return UIColor(red: CGFloat(rgb.0) / 255, green: CGFloat(rgb.1) / 255, blue: CGFloat(rgb.2) / 255, alpha: 1)
    }
}

enum TerminalPaging {
    /// 一次「翻页」发几格滚轮（每格通常滚 3 行左右）。
    static let wheelStepsPerPage = 6
}
