import SwiftTerm
import SwiftUI
import UIKit
import os

private let log = Logger(subsystem: "com.ccpanes.ios", category: "terminal-host")

/// SwiftUI 包装：把 SwiftTerm 的 TerminalView 绑定到 TerminalSession。
struct TerminalHost: UIViewRepresentable {
    let session: TerminalSession
    /// iPad 多窗格：一次性键盘请求的序号（⌘[ / ⌘] 切窗格后接住键盘）。0 = 没有发给本格的请求。
    /// 只在出现**新的非零序号**时抢焦点；回到 0 不算新请求（点按切窗格不弹软键盘）。
    var focusRequest = 0
    /// 抢到焦点后回报消费的序号，外层据此清掉请求（不随窗口恢复重放）。
    var onFocusConsumed: ((Int) -> Void)?
    /// iPad 多窗格：点到终端（不拦截触摸）时通知外层把本窗格设为获焦。
    var onTouch: (() -> Void)?

    func makeUIView(context: Context) -> TerminalContainer {
        let container = TerminalContainer()
        container.onInput = { [weak session] text in session?.send(text) }
        container.onLocalGrid = { [weak session] grid in session?.localGridChanged(grid) }
        container.onUnderfillChanged = { [weak session] underfills in session?.paneUnderfillChanged(underfills) }
        container.onOverflowChanged = { [weak session] overflows in session?.paneOverflowChanged(overflows) }
        session.sink = container
        return container
    }

    func updateUIView(_ container: TerminalContainer, context: Context) {
        container.keyBarPlacement = context.environment.terminalKeyBarPlacement
        container.ptyGeometry = session.ptyGeometry
        container.isEditable = session.isInteractive
        container.onTouch = onTouch
        if TerminalFocusGate.shouldFocus(request: focusRequest, last: context.coordinator.lastFocus) {
            context.coordinator.lastFocus = focusRequest
            let serial = focusRequest
            let consumed = onFocusConsumed
            // 等本轮布局落定再抢焦点（窗格刚出现时视图还没进窗口）
            DispatchQueue.main.async {
                container.focusTerminal()
                consumed?(serial)
            }
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    final class Coordinator {
        var lastFocus = 0
    }
}

/// 按键栏放哪：iPhone = 软键盘上方（inputAccessoryView，随键盘出现、横跨全屏）；
/// iPad 工作台 = 嵌在终端分屏底部（宽度与分屏一致，只在聚焦的分屏显示）。
enum TerminalKeyBarPlacement: Equatable, Sendable {
    case keyboardAccessory
    case inline(visible: Bool)

    var isInline: Bool { if case .inline = self { true } else { false } }
}

extension EnvironmentValues {
    @Entry var terminalKeyBarPlacement: TerminalKeyBarPlacement = .keyboardAccessory
}

/// 跟随 PTY 网格时「明显放不满」的判定：剩余宽度或高度超过窗格的 15%。
/// 此时终端贴左上、右 / 下方大块留黑，外层据此给出「适配本机」入口。
enum TerminalFill {
    static let threshold: CGFloat = 0.15

    static func underfills(grid: CGSize, area: CGSize) -> Bool {
        guard area.width > 0, area.height > 0 else { return false }
        let spareWidth = (area.width - grid.width) / area.width
        let spareHeight = (area.height - grid.height) / area.height
        return spareWidth > threshold || spareHeight > threshold
    }

    /// 已缩到最小字号仍放不下（要横向 / 纵向滚动才能看全）。半格余量不算，留 1pt 浮点容差。
    static func overflows(grid: CGSize, area: CGSize, slack: CGSize) -> Bool {
        guard area.width > 0, area.height > 0 else { return false }
        return grid.width - slack.width > area.width + 1 || grid.height - slack.height > area.height + 1
    }
}

/// 终端字号范围。跟随电脑网格时在 `minimum...fitMaximum` 之间取能放下整屏的最大值。
///
/// 下限就是「还读得清」的最小字号：电脑端一屏常有 150～250 列，手机竖屏为了塞下整屏会缩到
/// 3～5pt，根本没法看。所以到下限就不再缩，改由外层横向滚动，并给出「适配本机」入口
/// （把 PTY 改成本机网格，CLI 按手机宽度重新排版）。
enum TerminalFontLimits {
    /// 「适配本机」网格与未知网格时用的字号。
    static let comfortable: CGFloat = BuildTarget.isPad ? 15 : 13
    static let fitMaximum: CGFloat = BuildTarget.isPad ? 22 : 18
    static let minimum: CGFloat = BuildTarget.isPad ? 6 : 10
}

/// 键盘请求闸门：只认新出现的非零序号。
enum TerminalFocusGate {
    static func shouldFocus(request: Int, last: Int) -> Bool { request > 0 && request != last }
}

/// 承载 TerminalView 的容器。
///
/// 共享 PTY 的网格属于 PTY（通常由电脑端决定）：本端终端的列数 / 行数**恒等于**
/// PTY 网格，绝不按窗格宽度重新折行——否则 Ink 等 TUI 的光标相对定位、擦行、
/// 分隔线全部错位。字号取能完整放下 PTY 网格的最大值：窗格大就放大（不超过 `fitMaxFontSize`），
/// 窗格小就缩小，但不低于还读得清的 `minFontSize`（见 `TerminalFontLimits`）；再放不下就在外层
/// viewport 里横向 / 纵向滚动，并上报 overflow 让外层给出「适配本机」入口。
/// 「适配本机」则反过来把 PTY 改成本机网格。
@MainActor
final class TerminalContainer: UIView, TerminalSink, TerminalViewDelegate {
    var onInput: ((String) -> Void)?
    /// 本机窗格以舒适字号能容纳的网格（「适配本机」用），布局变化时上报。
    var onLocalGrid: ((TerminalGeometry) -> Void)?
    /// 跟随 PTY 网格时网格明显放不满窗格（见 `TerminalFill`）的变化回报，供外层给出「适配本机」入口。
    var onUnderfillChanged: ((Bool) -> Void)?
    /// 当前是否明显放不满（测试核对用）。
    private(set) var underfills = false
    /// 到了最小字号仍放不下、需要滚动才能看全时的变化回报，同样供外层给出「适配本机」入口。
    var onOverflowChanged: ((Bool) -> Void)?
    private(set) var overflows = false
    var ptyGeometry: TerminalGeometry? {
        didSet { if oldValue != ptyGeometry { setNeedsLayout() } }
    }
    var isEditable = true
    var keyBarPlacement: TerminalKeyBarPlacement = .keyboardAccessory {
        didSet {
            guard oldValue != keyBarPlacement else { return }
            installKeyBar()
            setNeedsLayout()
        }
    }
    /// 嵌入式按键栏（`.inline(visible: true)` 时）。
    private var inlineKeyBar: TerminalKeyBar?
    /// 按键栏是否该出现（设置「按键栏」× 实体键盘在场，HardwareKeyboard.swift）。
    private var keyBarAllowed = TerminalKeyBarMode.current.showsKeyBar(hardwareKeyboard: HardwareKeyboard.isConnected)
    /// 触摸终端时回调（不吞触摸，SwiftTerm 照常处理选择 / 弹键盘）。
    var onTouch: (() -> Void)? {
        didSet { touchRecognizer.isEnabled = onTouch != nil }
    }

    private var terminalView: TerminalView
    /// 终端比窗格大时（已到最小字号）承担滚动；放得下时内容尺寸 = 窗格，不滚。
    private let viewport = UIScrollView()
    private lazy var touchRecognizer: UITapGestureRecognizer = {
        let recognizer = UITapGestureRecognizer(target: self, action: #selector(touched))
        recognizer.cancelsTouchesInView = false
        recognizer.delaysTouchesBegan = false
        recognizer.delegate = self
        recognizer.isEnabled = false
        return recognizer
    }()
    private var appliedFontSize: CGFloat = 0
    private var appliedGrid: TerminalGeometry?
    /// 上次算字号的输入（网格 + 区域）：没变就沿用，免得每次 layout 都逐档试字号。
    private var fitKey: FitKey?
    private var reportedLocalGrid: TerminalGeometry?
    /// SwiftTerm 实际生效的网格（sizeChanged 回报），用于核对是否与 PTY 一致。
    private(set) var renderedGrid: TerminalGeometry?

    /// 舒适字号：「适配本机」网格与未知网格时用。
    private var comfortableFontSize: CGFloat { TerminalFontLimits.comfortable }

    /// 跟随 PTY 网格时可放大到的上限（iPad 22pt / iPhone 18pt）。
    private var fitMaxFontSize: CGFloat { TerminalFontLimits.fitMaximum }

    private var minFontSize: CGFloat { TerminalFontLimits.minimum }

    override init(frame: CGRect) {
        terminalView = TerminalView(frame: .zero)
        super.init(frame: frame)
        backgroundColor = .black
        viewport.backgroundColor = .black
        viewport.bounces = false
        // 电脑网格比手机宽时外层只该横向拖：锁定方向，竖向手势留给终端自己的回滚滚动，两层不抢
        viewport.isDirectionalLockEnabled = true
        viewport.showsHorizontalScrollIndicator = true
        viewport.contentInsetAdjustmentBehavior = .never
        viewport.keyboardDismissMode = .none
        addSubview(viewport)
        installTerminalView()
        addGestureRecognizer(touchRecognizer)
        // selector 式观察者随对象释放自动注销
        for name in HardwareKeyboard.changeNotifications {
            NotificationCenter.default.addObserver(self, selector: #selector(keyBarConditionsChanged), name: name, object: nil)
        }
    }

    /// 实体键盘接入 / 断开、或设置里改了「按键栏」：重算显隐（嵌入模式下终端高度随之变化）。
    @objc private func keyBarConditionsChanged() {
        let allowed = TerminalKeyBarMode.current.showsKeyBar(hardwareKeyboard: HardwareKeyboard.isConnected)
        guard allowed != keyBarAllowed else { return }
        keyBarAllowed = allowed
        installKeyBar()
        setNeedsLayout()
    }

    @objc private func touched() { onTouch?() }

    /// 让终端接住硬件键盘输入。
    func focusTerminal() {
        guard window != nil, !terminalView.isFirstResponder else { return }
        _ = terminalView.becomeFirstResponder()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    // MARK: TerminalSink

    func reset(geometry: TerminalGeometry?) {
        // 每次 attach 换一个全新的 TerminalView：避免旧屏幕/滚动区残留
        let wasFirstResponder = terminalView.isFirstResponder
        terminalView.removeFromSuperview()
        terminalView = TerminalView(frame: .zero)
        appliedFontSize = 0
        appliedGrid = nil
        fitKey = nil
        renderedGrid = nil
        ptyGeometry = geometry
        installTerminalView()
        applyLayout()
        if wasFirstResponder { _ = terminalView.becomeFirstResponder() }
    }

    func resize(geometry: TerminalGeometry) {
        // 同步换网格：紧随其后的 write 必须按新网格解析
        ptyGeometry = geometry
        applyLayout()
    }

    func write(_ text: String) {
        terminalView.feed(text: text)
    }

    // MARK: Layout

    override func layoutSubviews() {
        super.layoutSubviews()
        applyLayout()
    }

    override func safeAreaInsetsDidChange() {
        super.safeAreaInsetsDidChange()
        if keyBarPlacement.isInline { setNeedsLayout() }
    }

    /// 嵌入式按键栏的高度：只要是嵌入模式就预留（按焦点显隐时「适配本机」网格不变，PTY 不会来回改尺寸）；
    /// 按键栏整体关掉（实体键盘 / 设置）时不预留。
    private var reservedKeyBarHeight: CGFloat {
        keyBarPlacement.isInline && keyBarAllowed ? TerminalKeyBar.inlineHeight + safeAreaInsets.bottom : 0
    }

    /// 终端内边距（边距区是容器自己的黑底，见 `TerminalPadding`）。
    let padding = TerminalPadding.current

    /// 终端可用区域：先让出嵌入按键栏（含 Home 指示条的安全区），再扣内边距。
    /// 按键栏贴底、与窗格同宽，不受内边距影响。
    private var terminalBounds: CGRect {
        guard let inlineKeyBar else { return TerminalPadding.content(of: bounds, insets: padding) }
        let barHeight = TerminalKeyBar.inlineHeight
        let bottom = max(0, bounds.height - safeAreaInsets.bottom - barHeight)
        inlineKeyBar.frame = CGRect(x: 0, y: bottom, width: bounds.width, height: barHeight)
        return TerminalPadding.content(of: CGRect(x: 0, y: 0, width: bounds.width, height: bottom), insets: padding)
    }

    /// 终端视图在容器坐标系里的位置（测试核对内边距用）。
    var terminalFrame: CGRect { terminalView.convert(terminalView.bounds, to: self) }

    private func applyLayout() {
        let bounds = terminalBounds
        viewport.frame = bounds
        let hasBounds = bounds.width > 0 && bounds.height > 0
        if hasBounds { reportLocalGrid() }
        let scale = window?.screen.scale ?? UIScreen.main.scale
        guard let grid = ptyGeometry else {
            // 网格未知（旧服务端）：按窗格自适应
            guard hasBounds else { return }
            setFontSize(comfortableFontSize)
            setTerminalFrame(bounds.size)
            viewport.contentSize = bounds.size
            terminalView.layoutIfNeeded()
            updateUnderfill(false)
            updateOverflow(false)
            return
        }
        // 窗格还没尺寸（快照先于首次布局到达）也要先把网格定成 PTY 网格：否则 SwiftTerm
        // 按默认 80 列解析回放，等布局落定再 resize 时整屏已经折乱
        let size = hasBounds
            ? fittedFontSize(grid: grid, area: bounds.size, scale: scale)
            : (appliedFontSize > 0 ? appliedFontSize : comfortableFontSize)
        let cell = TerminalCellMetrics.cell(fontSize: size, scale: scale)
        // 恰好 cols×rows 格 + 半格余量：SwiftTerm 按 floor(边长 / 格) 取网格，余量吸收浮点误差
        let content = CGSize(width: CGFloat(grid.cols) * cell.width + cell.width / 2,
                             height: CGFloat(grid.rows) * cell.height + cell.height / 2)
        let regrid = grid != appliedGrid || abs(size - appliedFontSize) > 0.01
        // 一律贴左上（只留 TerminalPadding 的固定内边距）：放不满时右侧 / 下方是同色黑底，
        // 不居中——居中会在左右各空出一大块，看着像边距过宽；放不下时交给 viewport 滚动
        // 先定 frame 再换字号：换字号时 SwiftTerm 按当前 frame 重算网格，一步到位不经过中间网格
        setTerminalFrame(content)
        setFontSize(size)
        viewport.contentSize = content
        terminalView.layoutIfNeeded()
        if hasBounds {
            updateUnderfill(TerminalFill.underfills(grid: content, area: bounds.size))
            let slack = CGSize(width: cell.width / 2, height: cell.height / 2)
            updateOverflow(TerminalFill.overflows(grid: content, area: bounds.size, slack: slack))
        }
        if regrid, hasBounds {
            appliedGrid = grid
            // 放不下时（已到最小字号）停在左下：TUI 的输入框与状态行在底部
            let bottom = max(0, content.height - bounds.height)
            viewport.contentOffset = CGPoint(x: 0, y: bottom)
            if let rendered = renderedGrid, rendered != grid {
                log.error("grid mismatch: pty \(grid.cols)x\(grid.rows) rendered \(rendered.cols)x\(rendered.rows)")
            }
        }
    }

    private func setFontSize(_ size: CGFloat) {
        guard abs(size - appliedFontSize) > 0.01 else { return }
        appliedFontSize = size
        terminalView.font = TerminalCellMetrics.font(size)
    }

    private func fittedFontSize(grid: TerminalGeometry, area: CGSize, scale: CGFloat) -> CGFloat {
        let key = FitKey(grid: grid, area: area, scale: scale, max: fitMaxFontSize, min: minFontSize)
        if key == fitKey, appliedFontSize > 0 { return appliedFontSize }
        fitKey = key
        return TerminalCellMetrics.fittingFontSize(cols: grid.cols, rows: grid.rows, in: area,
                                                   maxSize: key.max, minSize: key.min, scale: scale)
    }

    private struct FitKey: Equatable {
        var grid: TerminalGeometry
        var area: CGSize
        var scale: CGFloat
        var max: CGFloat
        var min: CGFloat
    }

    private func setTerminalFrame(_ size: CGSize) {
        let frame = CGRect(origin: .zero, size: size)
        if terminalView.frame != frame { terminalView.frame = frame }
    }

    /// 只在翻转时回报；异步投递，避免在 SwiftUI 更新 / 布局过程中改可观察状态。
    private func updateUnderfill(_ value: Bool) {
        guard value != underfills else { return }
        underfills = value
        let report = onUnderfillChanged
        DispatchQueue.main.async { report?(value) }
    }

    private func updateOverflow(_ value: Bool) {
        guard value != overflows else { return }
        overflows = value
        let report = onOverflowChanged
        DispatchQueue.main.async { report?(value) }
    }

    private func reportLocalGrid() {
        guard let grid = comfortableGrid(), grid != reportedLocalGrid else { return }
        reportedLocalGrid = grid
        if keyBarPlacement.isInline { TerminalLaunchFit.notePaneGrid(grid) }
        onLocalGrid?(grid)
    }

    /// 以舒适字号计算的本机网格（「适配本机」用）。
    func comfortableGrid() -> TerminalGeometry? {
        let height = bounds.height - reservedKeyBarHeight
        guard bounds.width > 0, height > 0 else { return nil }
        let area = TerminalPadding.content(of: CGRect(x: 0, y: 0, width: bounds.width, height: height), insets: padding)
        let cell = TerminalCellMetrics.cell(fontSize: comfortableFontSize, scale: window?.screen.scale ?? UIScreen.main.scale)
        return TerminalPadding.grid(in: area.size, cell: cell)
    }

    private func installTerminalView() {
        terminalView.terminalDelegate = self
        terminalView.nativeBackgroundColor = .black
        terminalView.nativeForegroundColor = UIColor(white: 0.9, alpha: 1)
        terminalView.optionAsMetaKey = true
        // GPU 渲染：默认的 Core Graphics 路径在主线程用 CoreText 重画整块终端，滑动回滚时每帧都重画，
        // 120Hz 屏上明显掉帧。Metal 不可用（极少数设备 / 模拟器异常）时留在 CG 路径。
        do {
            try terminalView.setUseMetal(true)
        } catch {
            log.error("metal renderer unavailable: \(String(describing: error), privacy: .public)")
        }
        installKeyBar()
        viewport.addSubview(terminalView)
        setNeedsLayout()
    }

    /// 换掉 SwiftTerm 默认按键栏：⌃C / ⇧Tab / ⌃O / ⌃R 一键可达，F 键收进「更多」（TerminalKeyBar.swift）。
    /// iPad 工作台改为嵌在本分屏底部，软键盘上方不再挂一条横跨全屏的栏。
    /// 有实体键盘（设置为「自动」时）或设置为「始终隐藏」：两种放置都不挂栏。
    private func installKeyBar() {
        inlineKeyBar?.removeFromSuperview()
        inlineKeyBar = nil
        switch keyBarPlacement {
        case .keyboardAccessory:
            terminalView.inputAccessoryView = keyBarAllowed ? TerminalKeyBar(terminalView: terminalView) : nil
        case .inline(let visible):
            terminalView.inputAccessoryView = nil
            if visible, keyBarAllowed {
                let bar = TerminalKeyBar(terminalView: terminalView, inline: true)
                addSubview(bar)
                inlineKeyBar = bar
            }
        }
        if terminalView.isFirstResponder { terminalView.reloadInputViews() }
    }

    // MARK: TerminalViewDelegate

    func send(source: TerminalView, data: ArraySlice<UInt8>) {
        guard isEditable else { return }
        let text = String(decoding: data, as: UTF8.self)
        if TerminalReplyFilter.isAutomaticReply(text) { return }
        onInput?(text)
    }

    func sizeChanged(source: TerminalView, newCols: Int, newRows: Int) {
        guard source === terminalView else { return }
        renderedGrid = TerminalGeometry(cols: newCols, rows: newRows)
    }
    func setTerminalTitle(source: TerminalView, title: String) {}
    func hostCurrentDirectoryUpdate(source: TerminalView, directory: String?) {}
    func scrolled(source: TerminalView, position: Double) {}
    func requestOpenLink(source: TerminalView, link: String, params: [String: String]) {
        if let url = URL(string: link), ["http", "https"].contains(url.scheme) {
            UIApplication.shared.open(url)
        }
    }
    func bell(source: TerminalView) {}
    func clipboardCopy(source: TerminalView, content: Data) {
        if let text = String(data: content, encoding: .utf8) { UIPasteboard.general.string = text }
    }
    func iTermContent(source: TerminalView, content: ArraySlice<UInt8>) {}
    func rangeChanged(source: TerminalView, startY: Int, endY: Int) {}
}

extension TerminalContainer: UIGestureRecognizerDelegate {
    nonisolated func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer,
                                       shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool { true }
}
