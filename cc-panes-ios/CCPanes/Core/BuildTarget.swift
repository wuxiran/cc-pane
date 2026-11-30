import Foundation

/// 编译期区分 iPhone App（CCPanes）与 iPad App（CCPanesPad），替代运行时 sizeClass / idiom 判断。
enum BuildTarget {
    #if CCPANES_PAD
    static let isPad = true
    #else
    static let isPad = false
    #endif

    /// 本机设备名（文案用）：「本机 iPad」/「本机 iPhone」。
    static var deviceName: String { isPad ? "iPad" : "iPhone" }
    /// 口语称呼：「在 iPad 上」/「在手机上」。
    static var deviceNoun: String { isPad ? "iPad" : "手机" }
    /// 本机设备的 SF Symbol。
    static var deviceSymbol: String { isPad ? "ipad" : "iphone" }
    /// 本机设备的 SF Symbol（带刘海的大图标款）。
    static var deviceSymbolLarge: String { isPad ? "ipad" : "iphone.gen3" }
}
