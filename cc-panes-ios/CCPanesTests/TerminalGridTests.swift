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
