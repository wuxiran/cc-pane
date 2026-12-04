import XCTest
@testable import CCPanes

/// 「更多」按键面板：键 → 字节序列、粘滞修饰键、固定到按键栏的持久化。
final class TerminalExtraKeysTests: XCTestCase {
    private func chunks(_ id: String, appCursor: Bool = false) throws -> [[UInt8]] {
        let key = try XCTUnwrap(ExtraKeyCatalog.key(id), id)
        return ExtraKeyCatalog.chunks(key, applicationCursor: appCursor)
    }

    private func bytes(_ s: String) -> [UInt8] { Array(s.utf8) }

    func testControlGroupBytes() throws {
        let expected: [(String, UInt8)] = [("a", 0x01), ("b", 0x02), ("d", 0x04), ("e", 0x05), ("g", 0x07),
                                           ("k", 0x0b), ("l", 0x0c), ("t", 0x14), ("u", 0x15), ("w", 0x17),
                                           ("y", 0x19), ("z", 0x1a)]
        for (letter, byte) in expected {
            XCTAssertEqual(try chunks("ctrl-\(letter)"), [[byte]], "⌃\(letter)")
        }
    }

    func testNavigationRespectsApplicationCursorMode() throws {
        XCTAssertEqual(try chunks("home"), [bytes("\u{1b}[H")])
        XCTAssertEqual(try chunks("home", appCursor: true), [bytes("\u{1b}OH")])
        XCTAssertEqual(try chunks("end"), [bytes("\u{1b}[F")])
        XCTAssertEqual(try chunks("end", appCursor: true), [bytes("\u{1b}OF")])
        XCTAssertEqual(try chunks("pgup"), [bytes("\u{1b}[5~")])
        XCTAssertEqual(try chunks("pgdn"), [bytes("\u{1b}[6~")])
        XCTAssertEqual(try chunks("alt-left"), [bytes("\u{1b}b")])
        XCTAssertEqual(try chunks("alt-right"), [bytes("\u{1b}f")])
        // 带修饰的方向键不随 DECCKM 变
        XCTAssertEqual(try chunks("ctrl-left", appCursor: true), [bytes("\u{1b}[1;5D")])
        XCTAssertEqual(try chunks("ctrl-right"), [bytes("\u{1b}[1;5C")])
        XCTAssertEqual(try chunks("del"), [bytes("\u{1b}[3~")])
        XCTAssertEqual(try chunks("alt-backspace"), [[0x1b, 0x7f]])
    }

    func testFunctionKeysF1ToF12() throws {
        XCTAssertEqual(try chunks("fn-1"), [bytes("\u{1b}OP")])
        XCTAssertEqual(try chunks("fn-4"), [bytes("\u{1b}OS")])
        XCTAssertEqual(try chunks("fn-5"), [bytes("\u{1b}[15~")])
        XCTAssertEqual(try chunks("fn-10"), [bytes("\u{1b}[21~")])
        XCTAssertEqual(try chunks("fn-11"), [bytes("\u{1b}[23~")])
        XCTAssertEqual(try chunks("fn-12"), [bytes("\u{1b}[24~")])
    }

    func testSymbolsAndCliShortcuts() throws {
        for symbol in ["|", "~", "`", "/", "\\", "{", "}", "[", "]", "<", ">", "$", "&", "*", ";"] {
            XCTAssertEqual(try chunks("sym-\(symbol)"), [bytes(symbol)], symbol)
        }
        XCTAssertEqual(try chunks("cc-shift-tab"), [bytes("\u{1b}[Z")])
        XCTAssertEqual(try chunks("cc-esc-esc"), [[0x1b], [0x1b]], "Esc Esc 分两段发，不能合成 Alt+Esc")
        XCTAssertEqual(try chunks("cc-ctrl-o"), [[0x0f]])
        XCTAssertEqual(try chunks("cc-ctrl-r"), [[0x12]])
        XCTAssertEqual(try chunks("cc-alt-p"), [bytes("\u{1b}p")])
        XCTAssertEqual(try chunks("cx-ctrl-t"), [[0x14]])
        XCTAssertEqual(try chunks("cx-ctrl-j"), [[0x0a]])
        XCTAssertEqual(try chunks("mod-ctrl"), [], "修饰键本身不发字节")
    }

    func testCliGroupComesFirst() {
        XCTAssertEqual(ExtraKeyCatalog.groups(cliTool: "claude").first?.id, "claude")
        XCTAssertEqual(ExtraKeyCatalog.groups(cliTool: "Codex").first?.id, "codex")
        XCTAssertEqual(ExtraKeyCatalog.groups(cliTool: nil).first?.id, "modifiers")
        let ids = ExtraKeyCatalog.all.map(\.id)
        XCTAssertEqual(ids.count, Set(ids).count, "id 唯一（固定按 id 存）")
        XCTAssertEqual(Set(ExtraKeyCatalog.groups(cliTool: "claude").flatMap(\.keys).map(\.id)), Set(ids))
    }

    func testStickyControlOnTypedCharacters() {
        let ctrl = StickyModifier.control
        XCTAssertEqual(ctrl.apply(toTyped: "c"), [0x03])
        XCTAssertEqual(ctrl.apply(toTyped: "C"), [0x03])
        XCTAssertEqual(ctrl.apply(toTyped: "a"), [0x01])
        XCTAssertEqual(ctrl.apply(toTyped: "["), [0x1b])
        XCTAssertEqual(ctrl.apply(toTyped: "\\"), [0x1c])
        XCTAssertEqual(ctrl.apply(toTyped: " "), [0x00])
        XCTAssertEqual(ctrl.apply(toTyped: "?"), [0x7f])
        XCTAssertEqual(ctrl.apply(toTyped: "中"), Array("中".utf8), "非 ASCII 原样")
    }

    func testStickyOptionAndModifiersOnKeys() {
        XCTAssertEqual(StickyModifier.option.apply(toTyped: "b"), [0x1b, 0x62])
        XCTAssertEqual(StickyModifier.option.apply(toKey: [[0x7f]]), [[0x1b, 0x7f]])
        XCTAssertEqual(StickyModifier.option.apply(toKey: [bytes("\u{1b}[5~")]), [bytes("\u{1b}[5~")], "已是 ESC 开头不再加")
        XCTAssertEqual(StickyModifier.control.apply(toKey: [bytes("/")]), [[0x0f]])
        XCTAssertEqual(StickyModifier.control.apply(toKey: [bytes("\u{1b}OP")]), [bytes("\u{1b}OP")])
    }

    @MainActor
    func testPinsPersistAndAppearInRawKeyBar() {
        let defaults = UserDefaults(suiteName: "pins-\(UUID().uuidString)")!
        let pins = TerminalKeyPins(defaults: defaults)
        XCTAssertTrue(pins.ids.isEmpty)
        XCTAssertTrue(pins.toggle("home"))
        XCTAssertTrue(pins.toggle("cc-esc-esc"))
        XCTAssertFalse(pins.toggle("no-such-key"))
        XCTAssertEqual(TerminalKeyPins(defaults: defaults).ids, ["home", "cc-esc-esc"], "重开 App 后还在")
        pins.toggle("home")
        XCTAssertEqual(TerminalKeyPins(defaults: defaults).ids, ["cc-esc-esc"])
        // 满了不再收
        for key in ExtraKeyCatalog.all.prefix(20) where !pins.contains(key.id) { pins.toggle(key.id) }
        XCTAssertEqual(pins.ids.count, TerminalKeyPins.limit)
        // 原始终端按键栏：固定的键插在「更多」前面
        let middle = TerminalKeyBarLayout.middle(.primary, pinned: pins.keys.prefix(2).map { $0 })
        XCTAssertEqual(middle.last?.id, "panel")
        XCTAssertEqual(middle.dropLast().suffix(2).map(\.id), pins.keys.prefix(2).map { "pin-" + $0.id })
        // 旧数据里已不存在的 id 读出来时丢掉
        defaults.set(["gone", "home"], forKey: TerminalKeyPins.defaultsKey)
        XCTAssertEqual(TerminalKeyPins(defaults: defaults).ids, ["home"])
    }
}
