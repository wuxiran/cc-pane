import Foundation

/// 编译期区分 iPhone App（CCPanes）与 iPad App（CCPanesPad），替代运行时 sizeClass / idiom 判断。
enum BuildTarget {
    #if CCPANES_PAD
    static let isPad = true
    #else
    static let isPad = false
    #endif
}
