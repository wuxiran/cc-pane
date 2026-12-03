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

    func testBlankRunsCollapseToOneLineAndLeadingBlanksDrop() {
        let b = buffer(cols: 20, rows: 5)
        b.write("\r\n\r\n\r\nfirst\r\n\r\n\r\n\r\n\r\nsecond\r\n")
        for i in 0..<8 { b.write("x\(i)\r\n\r\n\r\n") }
        let out = texts(b)
        XCTAssertEqual(Array(out.prefix(4)), ["first", "", "second", "x0"])
        XCTAssertFalse(zip(out, out.dropFirst()).contains { $0.isEmpty && $1.isEmpty }, "没有连续空行：\(out)")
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

    func testScrollbackGrowsAndTrimsIncrementally() {
        let b = buffer(cols: 20, rows: 5)
        for i in 0..<12 { b.write("line \(i)\r\n") }
        XCTAssertEqual(texts(b), (0..<12).map { "line \($0)" })
        for i in 12..<20 { b.write("line \(i)\r\n") }
        b.write("\u{1b}[2Aedited")
        // 光标在第 20 行（空行）上移两行落到 "line 18"，覆盖前 6 个字符
        XCTAssertEqual(texts(b), (0..<18).map { "line \($0)" } + ["edited8", "line 19"])
    }

    func testFullScreenAppPagesWithMouseWheelOtherwisePgUp() {
        let b = buffer(cols: 80, rows: 24)
        XCTAssertFalse(b.isFullScreenApp)
        XCTAssertEqual(b.pageKeys(up: true), "\u{1b}[5~")
        XCTAssertEqual(b.pageKeys(up: false), "\u{1b}[6~")
        // Claude Code 全屏模式：进备用屏幕 + 开鼠标上报（SGR）
        b.write("\u{1b}[?1049h\u{1b}[?1000h\u{1b}[?1006h")
        XCTAssertTrue(b.isFullScreenApp)
        let up = b.pageKeys(up: true)
        XCTAssertTrue(up.hasPrefix("\u{1b}[<64;40;12M"))
        XCTAssertEqual(up.components(separatedBy: "\u{1b}[<64").count - 1, TerminalPaging.wheelStepsPerPage)
        XCTAssertTrue(b.pageKeys(up: false).hasPrefix("\u{1b}[<65;"))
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

/// 重建耗时：满回滚（3000 行 × 180 列）时只有屏幕在变，单次重建要足够快，不能挤占主线程。
@MainActor
final class ReflowBufferPerfTests: XCTestCase {
    func testRebuildWithFullScrollbackIsCheap() {
        let b = ReflowBuffer()
        b.reset(geometry: TerminalGeometry(cols: 180, rows: 40))
        let row = String(repeating: "abcdefghij", count: 15)
        for i in 0..<3200 { b.write("\u{1b}[3\(i % 7 + 1)m\(i) \(row)\u{1b}[0m\r\n") }
        b.rebuildNow()
        var spinner = 0
        let clock = ContinuousClock()
        let elapsed = clock.measure {
            for _ in 0..<20 {
                spinner += 1
                b.write("\r\u{1b}[2K* Working \(spinner)")
                b.rebuildNow()
            }
        }
        let perRebuild = (Double(elapsed.components.seconds) * 1000 + Double(elapsed.components.attoseconds) / 1e15) / 20
        print("REFLOW_REBUILD_MS", perRebuild, "converted", b.lastRebuildConverted, "lines", b.lines.count)
        // 只有正在重画的那一行要重新转换，回滚区不再重扫
        XCTAssertLessThanOrEqual(b.lastRebuildConverted, 2)
        XCTAssertEqual(b.lines.last?.text.string, "* Working 20")
        XCTAssertLessThan(elapsed, .milliseconds(20 * 8))
    }
}
