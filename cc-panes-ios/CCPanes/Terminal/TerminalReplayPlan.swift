import Foundation

/// 恢复快照的回放步骤：按 PTY 当时的网格写入，遇到窗口内 resize 先换网格再写。
///
/// raw VT 流（尤其 Ink 等 TUI 的「光标上移 N 行 + 擦行」差量重绘）只有在与 PTY
/// 相同的列数 / 行数下回放才正确——网格不对时旧帧擦不干净、长行被硬折行。
/// 与桌面端 `terminalReplayDelta.ts` 同口径。
enum TerminalReplayStep: Equatable, Sendable {
    case resize(TerminalGeometry)
    case write(String)
}

enum TerminalReplayPlan {
    struct Input {
        var photo: String? = nil
        var photoGeometry: TerminalGeometry? = nil
        var delta: String
        var deltaGeometry: TerminalGeometry? = nil
        var deltaResizes: [TerminalDeltaResize] = []
    }

    /// 手机打开会话时最多重放的 delta（UTF-16 码元）。阅读排版只留 3000 行回滚，1M 码元的
    /// 原始输出足够填满；更早的字节重放了也会被挤掉，只会拖慢打开。
    static let mobileMaxDelta = 1_000_000
    /// 首屏只拉这么多（约最后几屏），先显示、可输入；更早的历史在后台补（见 `TerminalSink.rebase`）。
    static let mobileTailDelta = 64_000
    /// 原始输出超过这么多码元时，3000 行回滚大概率装不下（列表顶部给「加载更早的输出」）。
    static let likelyOverflowsScrollback = 400_000
    static let trimPrefix = "\u{1b}[0m"

    /// 与电脑端 `trim_recovery_delta` 同规则：只留 delta 尾部，从截断点后第一个换行之后开始，
    /// 丢掉照片，起点网格取截断点处生效的网格，resize 偏移平移，前面补一个 SGR 复位。
    static func trimmed(_ input: Input, maxDelta: Int) -> Input {
        let units = Array(input.delta.utf16)
        guard units.count > maxDelta else { return input }
        let want = units.count - maxDelta
        var cut = units.count
        var index = want
        while index < units.count {
            if units[index] == 0x0A { cut = index + 1; break }
            index += 1
        }
        var geometry = input.deltaGeometry
        var kept: [TerminalDeltaResize] = []
        let shift = trimPrefix.utf16.count
        for mark in input.deltaResizes {
            if mark.offset <= cut {
                geometry = TerminalGeometry(cols: mark.cols, rows: mark.rows)
            } else {
                kept.append(TerminalDeltaResize(offset: mark.offset - cut + shift, cols: mark.cols, rows: mark.rows))
            }
        }
        let tail = String(decoding: units[cut...], as: UTF16.self)
        return Input(photo: nil, photoGeometry: nil, delta: trimPrefix + tail,
                     deltaGeometry: geometry ?? input.photoGeometry, deltaResizes: kept)
    }

    /// 回放起点网格：有照片按照片网格，否则按 delta 起点网格。
    static func initialGeometry(_ input: Input) -> TerminalGeometry? {
        if let photo = input.photo, !photo.isEmpty, let geometry = input.photoGeometry { return geometry }
        return input.deltaGeometry ?? input.photoGeometry
    }

    /// 回放结束时（= 快照时刻）PTY 的网格。
    static func finalGeometry(_ input: Input) -> TerminalGeometry? {
        if let last = input.deltaResizes.last { return TerminalGeometry(cols: last.cols, rows: last.rows) }
        return input.deltaGeometry ?? input.photoGeometry
    }

    /// 起点网格由调用方 reset 时设好；这里只产出其后的写入 / 换网格序列。
    static func steps(_ input: Input) -> [TerminalReplayStep] {
        var steps: [TerminalReplayStep] = []
        var current = initialGeometry(input)
        func resize(to geometry: TerminalGeometry?) {
            guard let geometry, geometry != current else { return }
            steps.append(.resize(geometry))
            current = geometry
        }
        if let photo = input.photo, !photo.isEmpty { steps.append(.write(photo)) }
        resize(to: input.deltaGeometry)
        guard !input.deltaResizes.isEmpty else {
            if !input.delta.isEmpty { steps.append(.write(input.delta)) }
            return steps
        }
        let units = Array(input.delta.utf16)
        var offset = 0
        for mark in input.deltaResizes {
            let end = min(max(0, mark.offset), units.count)
            if end > offset {
                steps.append(.write(String(decoding: units[offset..<end], as: UTF16.self)))
                offset = end
            }
            resize(to: TerminalGeometry(cols: mark.cols, rows: mark.rows))
        }
        if offset < units.count {
            steps.append(.write(String(decoding: units[offset...], as: UTF16.self)))
        }
        return steps
    }
}
