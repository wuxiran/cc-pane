import UIKit
import XCTest
@testable import CCPanes

/// 镜像终端的网格必须与 PTY 一致：回放顺序、尺寸下发、SwiftTerm 实际网格。
final class TerminalGridTests: XCTestCase {
    private func g(_ cols: Int, _ rows: Int) -> TerminalGeometry { TerminalGeometry(cols: cols, rows: rows) }

    func testDeltaIsSplitAtResizeOffsets() {
        let input = TerminalReplayPlan.Input(
            photo: "P", photoGeometry: g(80, 24),
            delta: "ab中cd", deltaGeometry: g(100, 30),
            deltaResizes: [TerminalDeltaResize(offset: 3, cols: 120, rows: 30),
                           TerminalDeltaResize(offset: 99, cols: 150, rows: 40)])
        XCTAssertEqual(TerminalReplayPlan.initialGeometry(input), g(80, 24))
        XCTAssertEqual(TerminalReplayPlan.steps(input), [
            .write("P"), .resize(g(100, 30)), .write("ab中"), .resize(g(120, 30)), .write("cd"), .resize(g(150, 40)),
        ])
        XCTAssertEqual(TerminalReplayPlan.finalGeometry(input), g(150, 40))
    }

    func testDeltaWithoutResizesWritesAtStartGeometry() {
        let input = TerminalReplayPlan.Input(delta: "xyz", deltaGeometry: g(200, 50))
        XCTAssertEqual(TerminalReplayPlan.initialGeometry(input), g(200, 50))
        XCTAssertEqual(TerminalReplayPlan.steps(input), [.write("xyz")])
        XCTAssertEqual(TerminalReplayPlan.finalGeometry(input), g(200, 50))
    }

    func testInputAndResizeUseDistinctVersionedRequests() throws {
        let input = try TerminalCommandFrame.encode(["type": "input", "data": "x"])
        let resize = try TerminalCommandFrame.encode(["type": "resize", "cols": 80, "rows": 24])
        let ids = try [input, resize].map { text -> UUID in
            let json = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
            XCTAssertEqual(json["version"] as? Int, 1)
            return try XCTUnwrap(UUID(uuidString: try XCTUnwrap(json["requestId"] as? String)))
        }
        XCTAssertNotEqual(ids[0], ids[1])
    }

    func testOutputFrameCarriesGeometry() {
        let frame = #"{"type":"output","data":"x","endSeq":7,"geometry":{"cols":200,"rows":50}}"#
        XCTAssertEqual(TerminalSocket.parse(.string(frame)), .output("x", endSeq: 7, geometry: g(200, 50)))
        XCTAssertEqual(TerminalSocket.parse(.string(#"{"type":"output","data":"y"}"#)), .output("y", endSeq: nil, geometry: nil))
    }

    func testFittingFontShrinksToMinimumThenStops() {
        let cell: (CGFloat, CGFloat) -> CGSize = { size, _ in CGSize(width: size * 0.6, height: size * 1.2) }
        // 100 列 × 0.6 × 10pt = 600 ≤ 600
        XCTAssertEqual(TerminalCellMetrics.fittingFontSize(cols: 100, rows: 10, in: CGSize(width: 600, height: 1000),
                                                           maxSize: 15, minSize: 5, scale: 2, cell: cell), 10)
        // 放不下 → 最小字号（交给 viewport 滚动）
        XCTAssertEqual(TerminalCellMetrics.fittingFontSize(cols: 1000, rows: 10, in: CGSize(width: 600, height: 1000),
                                                           maxSize: 15, minSize: 5, scale: 2, cell: cell), 5)
    }

    /// 窗格比 PTY 网格大：放大到能完整放下的最大字号，但不超过上限。
    func testFittingFontGrowsUpToMaximum() {
        let cell: (CGFloat, CGFloat) -> CGSize = { size, _ in CGSize(width: size * 0.6, height: size * 1.2) }
        // 60 列 × 0.6 × 20pt = 720 ≤ 720；行 20 × 1.2 × 20 = 480 ≤ 1000
        XCTAssertEqual(TerminalCellMetrics.fittingFontSize(cols: 60, rows: 20, in: CGSize(width: 720, height: 1000),
                                                           maxSize: 22, minSize: 6, scale: 2, cell: cell), 20)
        // 窗格极大 → 封顶 22
        XCTAssertEqual(TerminalCellMetrics.fittingFontSize(cols: 40, rows: 10, in: CGSize(width: 4000, height: 4000),
                                                           maxSize: 22, minSize: 6, scale: 2, cell: cell), 22)
        // 行数决定：30 行 × 1.2 × s ≤ 540 → s = 15
        XCTAssertEqual(TerminalCellMetrics.fittingFontSize(cols: 40, rows: 30, in: CGSize(width: 4000, height: 540),
                                                           maxSize: 22, minSize: 6, scale: 2, cell: cell), 15)
    }

    /// 真实字号：iPad 大窗格里小网格的终端铺满（字号大于舒适字号 15），不再只占左上角。
    @MainActor
    func testSmallPtyGridFillsLargePane() {
        let container = TerminalContainer(frame: CGRect(x: 0, y: 0, width: 1100, height: 900))
        container.reset(geometry: g(64, 30))
        container.layoutIfNeeded()
        XCTAssertEqual(container.renderedGrid, g(64, 30))
        let size = TerminalCellMetrics.fittingFontSize(cols: 64, rows: 30, in: CGSize(width: 1100, height: 900),
                                                       maxSize: 22, minSize: 6, scale: 2)
        XCTAssertGreaterThan(size, 15)
    }

    func testLaunchGridEstimateSubtractsSidebar() {
        let cell = CGSize(width: 10, height: 20)
        XCTAssertEqual(TerminalLaunchFit.estimate(window: CGSize(width: 1300, height: 1000), cell: cell, padding: .zero), g(100, 40))
        XCTAssertEqual(TerminalLaunchFit.estimate(window: CGSize(width: 600, height: 1000), cell: cell, padding: .zero), g(60, 40))
        XCTAssertEqual(TerminalLaunchFit.estimate(window: .zero, cell: cell), g(20, 5))
        // iPad 内边距 12 / 8：宽 1000 − 24 = 976 → 97 列；高 800 − 16 = 784 → 39 行
        let pad = TerminalPadding.insets(isPad: true)
        XCTAssertEqual(TerminalLaunchFit.estimate(window: CGSize(width: 1300, height: 1000), cell: cell, padding: pad), g(97, 39))
    }

    /// 内边距：网格按扣边距后的区域算，不多出一列被裁。
    func testPaddingContentAreaAndGrid() {
        let pad = TerminalPadding.insets(isPad: true)
        let area = TerminalPadding.content(of: CGRect(x: 0, y: 0, width: 500, height: 300), insets: pad)
        XCTAssertEqual(area, CGRect(x: 12, y: 8, width: 476, height: 284))
        // 不扣边距 500 / 10 = 50 列；扣了 476 / 10 = 47 列
        XCTAssertEqual(TerminalPadding.grid(in: area.size, cell: CGSize(width: 10, height: 20)), g(47, 14))
        XCTAssertEqual(TerminalPadding.content(of: CGRect(x: 0, y: 0, width: 10, height: 6), insets: pad).size, .zero)
        let phone = TerminalPadding.insets(isPad: false)
        XCTAssertLessThan(phone.left, pad.left)
    }

    /// 真实布局：终端视图整体落在内边距以内，PTY 网格仍完整放下；「适配本机」网格也扣了边距。
    @MainActor
    func testTerminalLaidOutInsidePadding() {
        let bounds = CGRect(x: 0, y: 0, width: 560, height: 900)
        let container = TerminalContainer(frame: bounds)
        container.reset(geometry: g(80, 30))
        container.layoutIfNeeded()
        XCTAssertEqual(container.renderedGrid, g(80, 30))
        let inner = TerminalPadding.content(of: bounds, insets: container.padding)
        let frame = container.terminalFrame
        XCTAssertGreaterThanOrEqual(frame.minX, inner.minX)
        XCTAssertGreaterThanOrEqual(frame.minY, inner.minY)
        // 字号按扣边距后的区域选：网格（不含半格余量）不超出右边距线
        let size = TerminalCellMetrics.fittingFontSize(cols: 80, rows: 30, in: inner.size, maxSize: TerminalFontLimits.fitMaximum,
                                                       minSize: TerminalFontLimits.minimum, scale: UIScreen.main.scale)
        XCTAssertLessThanOrEqual(frame.minX + 80 * TerminalCellMetrics.cell(fontSize: size, scale: UIScreen.main.scale).width,
                                 inner.maxX + 0.5)
        let cell = TerminalCellMetrics.cell(fontSize: TerminalFontLimits.comfortable, scale: UIScreen.main.scale)
        XCTAssertEqual(container.comfortableGrid(), TerminalPadding.grid(in: inner.size, cell: cell))
    }

    /// 电脑端的宽网格进手机竖屏：字号停在可读下限，不再缩到看不清；放不下的部分靠滚动，并上报 overflow。
    @MainActor
    func testWideDesktopGridStaysReadableAndScrolls() {
        // iPhone App 的下限是读得清的字号（本测试的宿主是 iPhone App）
        XCTAssertGreaterThanOrEqual(TerminalFontLimits.minimum, 10)
        let bounds = CGRect(x: 0, y: 0, width: 393, height: 700)
        let container = TerminalContainer(frame: bounds)
        container.reset(geometry: g(200, 50))
        container.layoutIfNeeded()
        // 网格仍是 PTY 网格（不重新折行）
        XCTAssertEqual(container.renderedGrid, g(200, 50))
        let minimumCell = TerminalCellMetrics.cell(fontSize: TerminalFontLimits.minimum, scale: UIScreen.main.scale)
        XCTAssertEqual(container.terminalFrame.width, 200 * minimumCell.width + minimumCell.width / 2, accuracy: 0.5)
        XCTAssertGreaterThan(container.terminalFrame.width, bounds.width)
        XCTAssertTrue(container.overflows)
        XCTAssertFalse(container.underfills)
        // 改成本机网格后放得下，不再提示
        container.resize(geometry: container.comfortableGrid()!)
        XCTAssertFalse(container.overflows)
    }

    func testOverflowIgnoresHalfCellSlack() {
        let area = CGSize(width: 400, height: 700)
        let slack = CGSize(width: 3, height: 7)
        XCTAssertFalse(TerminalFill.overflows(grid: CGSize(width: 403, height: 707), area: area, slack: slack))
        XCTAssertTrue(TerminalFill.overflows(grid: CGSize(width: 1200, height: 600), area: area, slack: slack))
        XCTAssertTrue(TerminalFill.overflows(grid: CGSize(width: 300, height: 900), area: area, slack: slack))
        XCTAssertFalse(TerminalFill.overflows(grid: .zero, area: .zero, slack: .zero))
    }

    /// 跟随电脑尺寸且放不满：网格贴左上（只留内边距），不水平居中；明显放不满时上报 underfill。
    @MainActor
    func testFollowGridAlignsTopLeftAndReportsUnderfill() {
        let bounds = CGRect(x: 0, y: 0, width: 1100, height: 900)
        let container = TerminalContainer(frame: bounds)
        container.reset(geometry: g(64, 30))
        container.layoutIfNeeded()
        let inner = TerminalPadding.content(of: bounds, insets: container.padding)
        XCTAssertEqual(container.terminalFrame.minX, inner.minX, accuracy: 0.5)
        XCTAssertEqual(container.terminalFrame.minY, inner.minY, accuracy: 0.5)
        XCTAssertTrue(container.underfills)
        // 换成本机能铺满的网格后不再提示
        container.resize(geometry: container.comfortableGrid()!)
        XCTAssertFalse(container.underfills)
    }

    func testFillThreshold() {
        let area = CGSize(width: 1000, height: 800)
        XCTAssertFalse(TerminalFill.underfills(grid: CGSize(width: 900, height: 780), area: area))
        XCTAssertTrue(TerminalFill.underfills(grid: CGSize(width: 840, height: 800), area: area))
        XCTAssertTrue(TerminalFill.underfills(grid: CGSize(width: 1000, height: 600), area: area))
        XCTAssertFalse(TerminalFill.underfills(grid: CGSize(width: 1200, height: 900), area: area))
        XCTAssertFalse(TerminalFill.underfills(grid: .zero, area: .zero))
    }

    /// 「适配本机」入口：只读时不出现。
    @MainActor
    func testFitLocalSuggestionRequiresWrite() {
        let api = APIClient(baseURL: URL(string: "http://127.0.0.1:1")!)
        let readOnly = TerminalSession(sessionId: "ro", api: api, canWrite: false)
        readOnly.paneUnderfillChanged(true)
        XCTAssertFalse(readOnly.suggestsFitLocal)
    }

    /// iPad 新建的会话默认开启「适配本机」。
    @MainActor
    func testRegisteredLaunchDefaultsToFitLocal() {
        TerminalLaunchFit.register(sessionId: "fit-1", grid: g(100, 40))
        defer { TerminalLaunchFit.consume("fit-1") }
        let api = APIClient(baseURL: URL(string: "http://127.0.0.1:1")!)
        XCTAssertTrue(TerminalSession(sessionId: "fit-1", api: api, canWrite: true).fitsLocal)
        XCTAssertFalse(TerminalSession(sessionId: "fit-1", api: api, canWrite: false).fitsLocal)
        XCTAssertFalse(TerminalSession(sessionId: "other", api: api, canWrite: true, fitByDefault: false).fitsLocal)
    }

    /// 打开已有会话：按「默认适配本机」开关决定，只读时永远不适配。
    @MainActor
    func testFitLocalByDefaultFollowsSettingAndWrite() {
        let api = APIClient(baseURL: URL(string: "http://127.0.0.1:1")!)
        XCTAssertTrue(TerminalSession(sessionId: "a", api: api, canWrite: true, fitByDefault: true).fitsLocal)
        XCTAssertFalse(TerminalSession(sessionId: "a", api: api, canWrite: false, fitByDefault: true).fitsLocal)
        XCTAssertFalse(TerminalSession(sessionId: "a", api: api, canWrite: true, fitByDefault: false).fitsLocal)
    }

    /// 默认关（不动电脑端尺寸）；用户改过以设置为准。
    func testFitDefaultSetting() {
        let defaults = UserDefaults.standard
        let saved = defaults.object(forKey: TerminalFitDefault.key)
        defer { defaults.set(saved, forKey: TerminalFitDefault.key) }
        defaults.removeObject(forKey: TerminalFitDefault.key)
        XCTAssertFalse(TerminalFitDefault.isOn)
        defaults.set(true, forKey: TerminalFitDefault.key)
        XCTAssertTrue(TerminalFitDefault.isOn)
    }

    /// 回归：iPad 窗格宽度与 PTY 列数无关，SwiftTerm 实际网格必须恰好等于 PTY 网格。
    @MainActor
    func testRenderedGridMatchesPtyGeometry() {
        for (width, height) in [(560.0, 1200.0), (393.0, 700.0), (1100.0, 800.0)] {
            for pty in [g(60, 40), g(148, 61), g(200, 50), g(272, 61)] {
                let container = TerminalContainer(frame: CGRect(x: 0, y: 0, width: width, height: height))
                container.reset(geometry: pty)
                container.layoutIfNeeded()
                XCTAssertEqual(container.renderedGrid, pty, "pane \(width)x\(height)")
                container.resize(geometry: g(pty.cols - 13, pty.rows - 3))
                XCTAssertEqual(container.renderedGrid, g(pty.cols - 13, pty.rows - 3), "live resize in \(width)x\(height)")
            }
        }
    }

    /// 快照可能先于首次布局到达：窗格还是 0 尺寸时也必须按 PTY 网格解析回放。
    @MainActor
    func testGridAppliedBeforeFirstLayout() {
        let container = TerminalContainer(frame: .zero)
        container.reset(geometry: g(200, 40))
        XCTAssertEqual(container.renderedGrid, g(200, 40))
        container.frame = CGRect(x: 0, y: 0, width: 560, height: 1200)
        container.layoutIfNeeded()
        XCTAssertEqual(container.renderedGrid, g(200, 40))
    }
}

/// 打开会话只重放 delta 尾部（与电脑端 `trim_recovery_delta` 同规则）。
final class TerminalReplayTrimTests: XCTestCase {
    func testShortDeltaUntouched() {
        let input = TerminalReplayPlan.Input(photo: "p", photoGeometry: TerminalGeometry(cols: 1, rows: 1), delta: "a\nb\n")
        let out = TerminalReplayPlan.trimmed(input, maxDelta: 100)
        XCTAssertEqual(out.photo, "p")
        XCTAssertEqual(out.delta, "a\nb\n")
    }

    func testCutsAtLineBoundaryDropsPhotoAndShiftsResizes() {
        let delta = "aaaa\nbbbb\ncc😀\ndddd\n"
        let input = TerminalReplayPlan.Input(
            photo: "photo", photoGeometry: TerminalGeometry(cols: 100, rows: 30), delta: delta,
            deltaGeometry: TerminalGeometry(cols: 120, rows: 40),
            deltaResizes: [TerminalDeltaResize(offset: 3, cols: 90, rows: 20),
                           TerminalDeltaResize(offset: 12, cols: 80, rows: 24),
                           TerminalDeltaResize(offset: 17, cols: 70, rows: 22)])
        let out = TerminalReplayPlan.trimmed(input, maxDelta: 12)
        let prefix = TerminalReplayPlan.trimPrefix
        XCTAssertNil(out.photo)
        XCTAssertEqual(out.delta, prefix + "cc😀\ndddd\n")
        XCTAssertEqual(out.deltaGeometry, TerminalGeometry(cols: 90, rows: 20))
        XCTAssertEqual(out.deltaResizes.map(\.offset), [2 + prefix.utf16.count, 7 + prefix.utf16.count])
        let units = Array(out.delta.utf16)
        XCTAssertEqual(String(decoding: units[(2 + prefix.utf16.count)...], as: UTF16.self), "😀\ndddd\n")
    }
}
