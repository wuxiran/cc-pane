import SwiftTerm
import SwiftUI
import UIKit

// 终端软键盘上方的按键栏：替换 SwiftTerm 默认的 TerminalAccessory（esc / ctrl / tab / ~ | / - / F1–F8 / 方向键）。
// 面向 Claude Code / Codex：⌃C、⇧Tab、⌃O、⌃R 一键可达，F 键收进「F 键」页；
// 末尾「更多」打开分组按键面板（TerminalMorePanel），面板里固定的键插在「更多」前面。
// 布局与字节映射是纯数据（`TerminalKeyBarLayout`），单测锁住；视图只负责摆放与派发。

/// 一个按键的动作。
enum TerminalKeyAction: Equatable, Sendable {
    /// 原样发出的字节（控制字符 / 转义序列 / 可打印字符）。
    case send([UInt8])
    /// ctrl 修饰键（粘滞：下一个按键带 ctrl，SwiftTerm 发送后自动复位）。
    case ctrlModifier
    /// 方向键：按终端当前光标模式（DECCKM）由 SwiftTerm 生成序列，长按连发。
    case arrow(TerminalArrow)
    /// 切换中段按键页（常用 ⇄ 更多）。
    case page(TerminalKeyPage)
    /// 触摸手势是否上报给程序（鼠标模式）。
    case toggleTouch
    /// 收起键盘。
    case dismissKeyboard
    /// 打开「更多」按键面板。
    case panel
    /// 从「更多」面板固定过来的键（`ExtraKeyCatalog` 的 id）。
    case extra(String)
}

enum TerminalArrow: Equatable, Sendable { case left, down, up, right }

enum TerminalKeyPage: Equatable, Sendable { case primary, more }

struct TerminalKeySpec: Equatable, Sendable, Identifiable {
    var id: String
    /// 按钮文字（有 symbol 时不显示）。
    var title: String
    var symbol: String?
    var accessibility: String
    var action: TerminalKeyAction
    /// 强调色（⌃C 中断）。
    var emphasized = false
}

/// 按键栏布局：左右两端固定、中段可横向滚动（iPhone 窄屏放不下时滑动；iPad 一般整排可见）。
enum TerminalKeyBarLayout {
    static let esc: UInt8 = 0x1b

    /// ⌃<字母> 的控制字节（A=0x01 … Z=0x1a）。
    static func control(_ letter: Character) -> UInt8 {
        let upper = letter.uppercased().unicodeScalars.first?.value ?? 0
        return UInt8(truncatingIfNeeded: upper & 0x1f)
    }

    static func key(_ id: String, _ title: String, symbol: String? = nil, _ accessibility: String,
                    _ action: TerminalKeyAction, emphasized: Bool = false) -> TerminalKeySpec {
        TerminalKeySpec(id: id, title: title, symbol: symbol, accessibility: accessibility, action: action,
                        emphasized: emphasized)
    }

    static func text(_ s: String, _ accessibility: String) -> TerminalKeySpec {
        key(s, s, accessibility, .send(Array(s.utf8)))
    }

    /// 左端固定：esc、⌃C（中断，最常用，任何宽度下都不滚走）。
    static let leading: [TerminalKeySpec] = [
        key("esc", "esc", "Escape", .send([esc])),
        key("ctrl-c", "⌃C", "Control C，中断", .send([control("c")]), emphasized: true),
    ]

    /// 中段「常用」页：Claude Code / Codex 的组合键在前（iPhone 窄屏不滑动也能看到 ⇧Tab / ⌃O / ⌃R），
    /// 符号键在后，最后是「更多」。
    static let primary: [TerminalKeySpec] = [
        key("shift-tab", "⇧Tab", "Shift Tab，切换权限模式", .send([esc, 0x5b, 0x5a])), // ESC [ Z
        key("ctrl-o", "⌃O", "Control O，展开详情", .send([control("o")])),
        key("ctrl-r", "⌃R", "Control R，搜索历史", .send([control("r")])),
        key("tab", "tab", symbol: "arrow.right.to.line", "Tab", .send([0x09])),
        key("ctrl", "ctrl", "Control 修饰键", .ctrlModifier),
        key("ctrl-d", "⌃D", "Control D", .send([control("d")])),
        key("ctrl-l", "⌃L", "Control L，清屏", .send([control("l")])),
        text("~", "波浪号"),
        text("|", "竖线"),
        text("/", "斜杠"),
        text("-", "减号"),
        key("more", "F键", "F1 到 F8 与触摸手势", .page(.more)),
        key("panel", "更多", symbol: "square.grid.3x3.fill", "更多按键", .panel),
    ]

    /// 常用页实际排布：固定的键插在「更多」前面。
    static func primary(pinned: [ExtraKey]) -> [TerminalKeySpec] {
        let extras = pinned.map { key("pin-" + $0.id, $0.label, $0.hint.isEmpty ? $0.label : "\($0.label)，\($0.hint)",
                                      .extra($0.id)) }
        return Array(primary.dropLast()) + extras + [primary.last!]
    }

    /// 中段「更多」页：F1–F8 与触摸上报开关（对这类 CLI 不常用）。
    static let more: [TerminalKeySpec] = [
        key("back", "返回", symbol: "chevron.backward", "返回常用按键", .page(.primary)),
    ] + (1...8).map { n in
        key("f\(n)", "F\(n)", "F\(n)", .send(functionKey(n)))
    } + [
        key("touch", "手势", symbol: "hand.draw", "触摸手势上报开关", .toggleTouch),
    ]

    /// 右端固定：方向键（选项菜单必需）+ 收键盘。
    static let trailing: [TerminalKeySpec] = [
        key("left", "←", symbol: "arrow.left", "左", .arrow(.left)),
        key("down", "↓", symbol: "arrow.down", "下", .arrow(.down)),
        key("up", "↑", symbol: "arrow.up", "上", .arrow(.up)),
        key("right", "→", symbol: "arrow.right", "右", .arrow(.right)),
        key("hide", "收起", symbol: "keyboard.chevron.compact.down", "收起键盘", .dismissKeyboard),
    ]

    static func middle(_ page: TerminalKeyPage, pinned: [ExtraKey] = []) -> [TerminalKeySpec] {
        page == .primary ? primary(pinned: pinned) : more
    }

    static var all: [TerminalKeySpec] { leading + primary + more + trailing }

    static func spec(_ id: String) -> TerminalKeySpec? { all.first { $0.id == id } }

    /// 粘滞 ctrl 作用到按键栏自己的键上：单字节可打印字符（0x20–0x7e）按 `& 0x1f` 折成控制字节
    /// （`/` → 0x0f、`-` → 0x0d…），多字节序列（⇧Tab、F 键）与本身已是控制字节的键原样发。
    static func applyingControl(_ bytes: [UInt8]) -> [UInt8] {
        guard bytes.count == 1, let byte = bytes.first, (0x20...0x7e).contains(byte) else { return bytes }
        return [byte & 0x1f]
    }

    /// ctrl 已锁定、但当前页看不到 ctrl 键（在「更多」页）时，在翻页键（更多 / 返回）上挂锁定标记。
    static func showsControlBadge(on spec: TerminalKeySpec, page: TerminalKeyPage, controlLocked: Bool) -> Bool {
        guard controlLocked, case .page = spec.action else { return false }
        return !middle(page).contains { $0.action == .ctrlModifier }
    }

    /// xterm 的 F1–F12：F1–F4 = SS3 P/Q/R/S，F5 起 CSI n ~（同 SwiftTerm EscapeSequences.cmdF）。
    static func functionKey(_ n: Int) -> [UInt8] {
        switch n {
        case 1...4: return [esc, 0x4f, UInt8(0x50 + n - 1)]
        default:
            let code = [5: "15", 6: "17", 7: "18", 8: "19", 9: "20", 10: "21", 11: "23", 12: "24"][n] ?? "15"
            return [esc, 0x5b] + Array(code.utf8) + [0x7e]
        }
    }
}

/// 按键栏视图（inputAccessoryView）。
@MainActor
final class TerminalKeyBar: UIInputView {
    private weak var terminalView: TerminalView?
    private let middleStack = UIStackView()
    private let scroll = UIScrollView()
    private var page: TerminalKeyPage = .primary
    private var ctrlButton: UIButton?
    private var touchButton: UIButton?
    /// 当前页的翻页键（更多 / 返回）与它身上的 ctrl 锁定标记。
    private var pageButton: (button: UIButton, spec: TerminalKeySpec, badge: UILabel)?
    private var repeatTimer: Timer?

    private var isPad: Bool { BuildTarget.isPad }
    /// 嵌在 iPad 分屏底部：分屏可能只有 400pt 宽，键距 / 键宽取 iPhone 与 iPad 之间，保证两端固定键放得下。
    private let inline: Bool

    /// 键距、键内边距、最小键宽、图标键宽：iPhone / iPad 软键盘上方 / iPad 分屏内。
    private func metric(phone: CGFloat, pad: CGFloat, inline inlineValue: CGFloat) -> CGFloat {
        inline ? inlineValue : (isPad ? pad : phone)
    }

    /// 嵌入终端分屏底部时的高度（iPad 工作台）。
    static let inlineHeight: CGFloat = 52

    /// `inline` = 嵌在 iPad 分屏底部而不是挂在软键盘上方：固定深色底（终端恒为黑底）。
    init(terminalView: TerminalView, inline: Bool = false) {
        self.terminalView = terminalView
        self.inline = inline
        let height: CGFloat = BuildTarget.isPad ? 52 : 44
        super.init(frame: CGRect(x: 0, y: 0, width: 320, height: height),
                   inputViewStyle: inline ? .default : .keyboard)
        allowsSelfSizing = true
        if inline {
            overrideUserInterfaceStyle = .dark
            backgroundColor = UIColor(white: 0.11, alpha: 1)
            accessibilityIdentifier = "terminal-key-bar"
        }
        build()
        // SwiftTerm 发送一次带 ctrl 的按键后自动复位修饰键：跟着取消高亮
        // （selector 形式：观察者随对象释放自动移除）
        NotificationCenter.default.addObserver(self, selector: #selector(ctrlReset),
                                               name: .terminalViewControlModifierReset, object: terminalView)
    }

    @objc private func ctrlReset() { syncControlIndicator() }

    /// ctrl 键高亮 + 「更多」页翻页键上的锁定标记，都跟 `terminalView.controlModifier` 走。
    private func syncControlIndicator() {
        let locked = terminalView?.controlModifier ?? false
        ctrlButton?.isSelected = locked
        if let pageButton {
            let show = TerminalKeyBarLayout.showsControlBadge(on: pageButton.spec, page: page, controlLocked: locked)
            pageButton.badge.isHidden = !show
            pageButton.button.accessibilityValue = show ? "Control 已锁定" : nil
        }
    }

    override func willMove(toWindow newWindow: UIWindow?) {
        super.willMove(toWindow: newWindow)
        // 键盘收起 / 视图离开窗口时手指抬起事件可能永远不来：连发必须在这里停
        if newWindow == nil { stopRepeat() }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    override var intrinsicContentSize: CGSize {
        CGSize(width: UIView.noIntrinsicMetric, height: isPad ? 52 : 44)
    }

    private func build() {
        let leading = row(TerminalKeyBarLayout.leading)
        let trailing = row(TerminalKeyBarLayout.trailing)
        middleStack.axis = .horizontal
        middleStack.spacing = spacing
        middleStack.translatesAutoresizingMaskIntoConstraints = false
        scroll.showsHorizontalScrollIndicator = false
        scroll.alwaysBounceHorizontal = true
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.addSubview(middleStack)
        fillMiddle()

        // 中段右缘渐隐：提示还能横滑（iPhone 窄屏）
        let middle = UIView()
        middle.addSubview(scroll)
        fade.isUserInteractionEnabled = false
        fade.translatesAutoresizingMaskIntoConstraints = false
        middle.addSubview(fade)
        let outer = UIStackView(arrangedSubviews: [leading, middle, trailing])
        outer.axis = .horizontal
        outer.spacing = spacing
        outer.translatesAutoresizingMaskIntoConstraints = false
        addSubview(outer)
        NSLayoutConstraint.activate([
            outer.leadingAnchor.constraint(equalTo: safeAreaLayoutGuide.leadingAnchor, constant: 4),
            outer.trailingAnchor.constraint(equalTo: safeAreaLayoutGuide.trailingAnchor, constant: -4),
            outer.topAnchor.constraint(equalTo: topAnchor, constant: 5),
            outer.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -5),
            scroll.leadingAnchor.constraint(equalTo: middle.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: middle.trailingAnchor),
            scroll.topAnchor.constraint(equalTo: middle.topAnchor),
            scroll.bottomAnchor.constraint(equalTo: middle.bottomAnchor),
            fade.trailingAnchor.constraint(equalTo: middle.trailingAnchor),
            fade.topAnchor.constraint(equalTo: middle.topAnchor),
            fade.bottomAnchor.constraint(equalTo: middle.bottomAnchor),
            fade.widthAnchor.constraint(equalToConstant: 18),
            middleStack.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor),
            middleStack.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor),
            middleStack.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor),
            middleStack.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor),
            middleStack.heightAnchor.constraint(equalTo: scroll.frameLayoutGuide.heightAnchor),
        ])
        leading.setContentHuggingPriority(.required, for: .horizontal)
        trailing.setContentHuggingPriority(.required, for: .horizontal)
        leading.setContentCompressionResistancePriority(.required, for: .horizontal)
        trailing.setContentCompressionResistancePriority(.required, for: .horizontal)
        middle.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        middle.setContentHuggingPriority(.defaultLow, for: .horizontal)
        scroll.delegate = self
    }

    private let fade = FadeView()

    override func layoutSubviews() {
        super.layoutSubviews()
        updateFade()
    }

    /// 内容放得下（iPad）或已滑到底时不显示渐隐。
    fileprivate func updateFade() {
        let remaining = scroll.contentSize.width - scroll.contentOffset.x - scroll.bounds.width
        fade.isHidden = remaining < 4
    }

    private var spacing: CGFloat { metric(phone: 4, pad: 6, inline: 5) }

    private func row(_ specs: [TerminalKeySpec]) -> UIStackView {
        let stack = UIStackView(arrangedSubviews: specs.map(makeButton))
        stack.axis = .horizontal
        stack.spacing = spacing
        return stack
    }

    private func fillMiddle() {
        middleStack.arrangedSubviews.forEach { $0.removeFromSuperview() }
        touchButton = nil
        ctrlButton = nil
        pageButton = nil
        for spec in TerminalKeyBarLayout.middle(page, pinned: TerminalKeyPins.shared.keys) {
            middleStack.addArrangedSubview(makeButton(spec))
        }
        syncControlIndicator()
        touchButton?.isSelected = !(terminalView?.allowMouseReporting ?? true)
        scroll.setContentOffset(.zero, animated: false)
    }

    private func makeButton(_ spec: TerminalKeySpec) -> UIButton {
        var config = UIButton.Configuration.filled()
        config.cornerStyle = .medium
        let inset = metric(phone: 5, pad: 10, inline: 7)
        config.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: inset, bottom: 0, trailing: inset)
        config.titleLineBreakMode = .byClipping
        if let symbol = spec.symbol {
            config.image = UIImage(systemName: symbol,
                                   withConfiguration: UIImage.SymbolConfiguration(pointSize: isPad ? 15 : 13, weight: .semibold))
        } else {
            // 系统字体：等宽字体里 ⌃ 会画成 ^、O 像 0
            var title = AttributedString(spec.title)
            title.font = UIFont.systemFont(ofSize: isPad ? 16 : 14, weight: .semibold)
            config.attributedTitle = title
        }
        let button = UIButton(configuration: config)
        let emphasized = spec.emphasized
        button.configurationUpdateHandler = { button in
            var c = button.configuration
            let selected = button.isSelected
            c?.baseBackgroundColor = selected ? .tintColor : Self.keyBackground
            c?.baseForegroundColor = selected ? .white : (emphasized ? .systemRed : .label)
            button.configuration = c
        }
        button.accessibilityLabel = spec.accessibility
        button.accessibilityIdentifier = "key-" + spec.id
        button.widthAnchor.constraint(greaterThanOrEqualToConstant: metric(phone: 32, pad: 44, inline: 38)).isActive = true
        if spec.symbol != nil {
            // 图标键定宽，避免 SF Symbol 的内在宽度把按钮撑大
            button.widthAnchor.constraint(equalToConstant: metric(phone: 34, pad: 48, inline: 40)).isActive = true
        }
        button.addAction(UIAction { [weak self] _ in self?.pressed(spec) }, for: .touchDown)
        if case .arrow = spec.action {
            for event: UIControl.Event in [.touchUpInside, .touchUpOutside, .touchCancel] {
                button.addAction(UIAction { [weak self] _ in self?.stopRepeat() }, for: event)
            }
        }
        switch spec.action {
        case .ctrlModifier: ctrlButton = button
        case .toggleTouch: touchButton = button
        case .page: pageButton = (button, spec, addControlBadge(to: button))
        default: break
        }
        return button
    }

    /// 翻页键右上角的「⌃」小角标：ctrl 锁定且 ctrl 键不在当前页时显示。
    private func addControlBadge(to button: UIButton) -> UILabel {
        let badge = UILabel()
        badge.text = "⌃"
        badge.font = UIFont.systemFont(ofSize: isPad ? 11 : 10, weight: .bold)
        badge.textColor = .white
        badge.textAlignment = .center
        badge.backgroundColor = .tintColor
        badge.layer.cornerRadius = 7
        badge.layer.masksToBounds = true
        badge.isHidden = true
        badge.isUserInteractionEnabled = false
        badge.translatesAutoresizingMaskIntoConstraints = false
        button.addSubview(badge)
        NSLayoutConstraint.activate([
            badge.widthAnchor.constraint(equalToConstant: 14),
            badge.heightAnchor.constraint(equalToConstant: 14),
            badge.topAnchor.constraint(equalTo: button.topAnchor, constant: 1),
            badge.trailingAnchor.constraint(equalTo: button.trailingAnchor, constant: -1),
        ])
        return badge
    }

    /// 键帽底色：浅色白、深色灰（贴近系统键盘）。
    private static let keyBackground = UIColor { traits in
        traits.userInterfaceStyle == .dark ? UIColor(white: 0.42, alpha: 1) : .white
    }

    private func pressed(_ spec: TerminalKeySpec) {
        guard let terminalView else { return }
        UIDevice.current.playInputClick()
        switch spec.action {
        case .send(let bytes):
            // 粘滞 ctrl 由按键栏自己的键消费（SwiftTerm 只在软键盘输入时消费它）
            terminalView.send(terminalView.controlModifier ? TerminalKeyBarLayout.applyingControl(bytes) : bytes)
            consumeControl()
        case .ctrlModifier:
            terminalView.controlModifier.toggle()
            syncControlIndicator()
        case .arrow(let arrow):
            sendArrow(arrow)
            consumeControl()
            startRepeat(arrow)
        case .page(let next):
            page = next
            fillMiddle()
        case .toggleTouch:
            terminalView.allowMouseReporting.toggle()
            touchButton?.isSelected = !terminalView.allowMouseReporting
        case .dismissKeyboard:
            _ = terminalView.resignFirstResponder()
        case .panel:
            presentPanel()
        case .extra(let id):
            if let key = ExtraKeyCatalog.key(id) { sendExtra(key) }
        }
    }

    /// 面板 / 固定键：修饰键 = 锁定 SwiftTerm 的粘滞 ctrl / meta（之后在软键盘上敲的字母带上它）；
    /// 其余按终端当前光标模式出字节，已锁定的修饰键作用在这个键上并复位；分段的停 35ms 再发下一段。
    private func sendExtra(_ key: ExtraKey) {
        guard let terminalView else { return }
        if case .modifier(let modifier) = key.action {
            switch modifier {
            case .control: terminalView.controlModifier.toggle()
            case .option: terminalView.metaModifier.toggle()
            }
            syncControlIndicator()
            return
        }
        // Home / End 没带修饰键：交给 SwiftTerm 按当前光标模式（DECCKM）发
        if case .cursor(let final) = key.action, !terminalView.controlModifier, !terminalView.metaModifier {
            if final == 0x48 { terminalView.sendKeyHome() } else { terminalView.sendKeyEnd() }
            return
        }
        var chunks = ExtraKeyCatalog.chunks(key, applicationCursor: false)
        if terminalView.controlModifier {
            chunks = StickyModifier.control.apply(toKey: chunks)
            consumeControl()
        }
        if terminalView.metaModifier {
            chunks = StickyModifier.option.apply(toKey: chunks)
            terminalView.metaModifier = false
        }
        for (index, chunk) in chunks.enumerated() {
            if index == 0 {
                terminalView.send(chunk)
            } else {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.035 * Double(index)) { [weak terminalView] in
                    terminalView?.send(chunk)
                }
            }
        }
    }

    /// 「更多」面板：从终端所在窗口弹出（按键栏本身挂在键盘窗口里，不能从它弹）；关掉后刷新固定键、键盘回来。
    private func presentPanel() {
        guard let terminalView, var presenter = terminalView.window?.rootViewController else { return }
        while let next = presenter.presentedViewController { presenter = next }
        let wasEditing = terminalView.isFirstResponder
        let armed: StickyModifier? = terminalView.controlModifier ? .control : (terminalView.metaModifier ? .option : nil)
        let touch = Binding<Bool>(get: { [weak terminalView] in terminalView?.allowMouseReporting ?? true },
                                  set: { [weak terminalView] on in terminalView?.allowMouseReporting = on })
        let panel = TerminalMorePanel(cliTool: nil, armed: armed, onKey: { [weak self] key in self?.sendExtra(key) },
                                      touchReporting: touch) { [weak self, weak terminalView] in
            guard let self else { return }
            self.page = .primary
            self.fillMiddle()
            if wasEditing { _ = terminalView?.becomeFirstResponder() }
        }
        let host = UIHostingController(rootView: panel)
        host.modalPresentationStyle = .pageSheet
        if let sheet = host.sheetPresentationController {
            sheet.detents = [.medium(), .large()]
            sheet.prefersGrabberVisible = true
        }
        presenter.present(host, animated: true)
    }

    /// 按键栏的键发出后复位粘滞 ctrl（置 false 会触发 SwiftTerm 的复位通知 → `syncControlIndicator`）。
    private func consumeControl() {
        guard let terminalView, terminalView.controlModifier else { return }
        terminalView.controlModifier = false
        syncControlIndicator()
    }

    private func sendArrow(_ arrow: TerminalArrow) {
        guard let terminalView else { return }
        switch arrow {
        case .left: terminalView.sendKeyLeft()
        case .down: terminalView.sendKeyDown()
        case .up: terminalView.sendKeyUp()
        case .right: terminalView.sendKeyRight()
        }
    }

    /// 长按 0.5s 后每 0.1s 连发。
    private func startRepeat(_ arrow: TerminalArrow) {
        stopRepeat()
        repeatTimer = Timer.scheduledTimer(withTimeInterval: 0.5, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.window != nil else { return }
                self.repeatTimer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] timer in
                    // 按键栏已释放：自己停掉，否则 repeats 的 Timer 会被 RunLoop 一直持有
                    guard let self else { timer.invalidate(); return }
                    MainActor.assumeIsolated { self.sendArrow(arrow) }
                }
            }
        }
    }

    private func stopRepeat() {
        repeatTimer?.invalidate()
        repeatTimer = nil
    }
}

extension TerminalKeyBar: UIScrollViewDelegate {
    func scrollViewDidScroll(_ scrollView: UIScrollView) { updateFade() }
}

/// 中段右缘的渐隐条（键盘底色 → 透明）。
private final class FadeView: UIView {
    override class var layerClass: AnyClass { CAGradientLayer.self }

    override func layoutSubviews() {
        super.layoutSubviews()
        let base = UIColor { $0.userInterfaceStyle == .dark ? UIColor(white: 0.17, alpha: 1) : UIColor(white: 0.82, alpha: 1) }
            .resolvedColor(with: traitCollection)
        let gradient = layer as! CAGradientLayer
        gradient.startPoint = CGPoint(x: 0, y: 0.5)
        gradient.endPoint = CGPoint(x: 1, y: 0.5)
        gradient.colors = [base.withAlphaComponent(0).cgColor, base.cgColor]
    }
}

extension TerminalKeyBar: UIInputViewAudioFeedback {
    nonisolated var enableInputClicksWhenVisible: Bool { true }
}
