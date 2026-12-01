import XCTest
@testable import CCPanes

/// 阅读排版：按电脑网格解析，再拼回逻辑行交给手机按自己的宽度折行。
@MainActor
final class ReflowBufferTests: XCTestCase {
    private func buffer(cols: Int, rows: Int = 10) -> ReflowBuffer {
        let b = ReflowBuffer()
        b.reset(geometry: TerminalGeometry(cols: cols, rows: rows))
        return b
    }

    private func texts(_ b: ReflowBuffer) -> [String] {
        b.rebuildNow()
        return b.lines.map(\.text.string)
    }

    func testSoftWrappedLineIsJoinedBack() {
        let b = buffer(cols: 10)
        b.write("0123456789abcdefghij-tail\r\nnext")
        XCTAssertEqual(texts(b), ["0123456789abcdefghij-tail", "next"])
    }

    func testHardLineBreaksAndBlankLinesStay() {
        let b = buffer(cols: 40)
        b.write("one\r\n\r\nthree   \r\n")
        // 行尾空格去掉；中间空行保留；光标以下的空行不显示
        XCTAssertEqual(texts(b), ["one", "", "three"])
    }

    func testCursorRedrawReplacesLineInPlace() {
        let b = buffer(cols: 40)
        b.write("status: running")
        let first = texts(b)
        b.write("\r\u{1b}[2Kstatus: done")
        XCTAssertEqual(texts(b), ["status: done"])
        XCTAssertEqual(b.lines.first?.id, 0)
        XCTAssertEqual(first, ["status: running"])
    }

    func testRuleLinesAndRightBorder() {
        let b = buffer(cols: 30)
        b.write("╭" + String(repeating: "─", count: 28) + "╮\r\n")
        b.write("│ > hello" + String(repeating: " ", count: 20) + "│\r\n")
        b.rebuildNow()
        XCTAssertEqual(b.lines.map(\.isRule), [true, false])
        XCTAssertEqual(b.lines[1].text.string, "│ > hello")
    }

    func testColorsBecomeAttributes() {
        let b = buffer(cols: 40)
        b.write("plain \u{1b}[31mred\u{1b}[0m")
        b.rebuildNow()
        let text = b.lines[0].text
        let red = text.attribute(.foregroundColor, at: 7, effectiveRange: nil) as? UIColor
        XCTAssertEqual(red, ReflowStyle.xterm(1))
    }

    func testResizeKeepsContent() {
        let b = buffer(cols: 20)
        b.write("hello world")
        b.resize(geometry: TerminalGeometry(cols: 12, rows: 10))
        XCTAssertEqual(texts(b), ["hello world"])
    }

    func testIsRule() {
        XCTAssertTrue(ReflowText.isRule("────────────"))
        XCTAssertTrue(ReflowText.isRule("╰──────────╯"))
        XCTAssertFalse(ReflowText.isRule("──── title ────"))
        XCTAssertFalse(ReflowText.isRule("───"))
    }

    func testDisplayModeDefaultsToReflowOnPhone() {
        let defaults = UserDefaults.standard
        let saved = defaults.object(forKey: TerminalDisplayMode.key)
        defer { defaults.set(saved, forKey: TerminalDisplayMode.key) }
        defaults.removeObject(forKey: TerminalDisplayMode.key)
        XCTAssertEqual(TerminalDisplayMode.current, BuildTarget.isPad ? .terminal : .reflow)
        defaults.set("terminal", forKey: TerminalDisplayMode.key)
        XCTAssertEqual(TerminalDisplayMode.current, .terminal)
    }
}
