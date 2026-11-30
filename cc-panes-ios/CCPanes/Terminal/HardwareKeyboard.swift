import Foundation
import GameController

// 实体键盘（妙控键盘 / 蓝牙键盘）在场时，终端按键栏的 esc / ⌃C / 方向键 / tab 键盘上都有，
// 再挂一条栏只是挤占终端高度。按键直通由 SwiftTerm 的 pressesBegan 负责（Ctrl / Esc / 方向键 / Tab），
// 这里只决定按键栏显不显示。

/// 设置 →「按键栏」。
enum TerminalKeyBarMode: String, CaseIterable, Identifiable, Sendable {
    /// 按是否连接实体键盘：有键盘隐藏，没有显示（默认）。
    case auto
    case always
    case never

    static let key = "terminal.keyBarMode"
    var id: String { rawValue }

    var label: String {
        switch self {
        case .auto: "自动（有实体键盘时隐藏）"
        case .always: "始终显示"
        case .never: "始终隐藏"
        }
    }

    static var current: TerminalKeyBarMode {
        UserDefaults.standard.string(forKey: key).flatMap(TerminalKeyBarMode.init(rawValue:)) ?? .auto
    }

    func showsKeyBar(hardwareKeyboard: Bool) -> Bool {
        switch self {
        case .auto: !hardwareKeyboard
        case .always: true
        case .never: false
        }
    }
}

/// 实体键盘是否在场（GameController 的 GCKeyboard.coalesced）。
enum HardwareKeyboard {
    @MainActor static var isConnected: Bool { GCKeyboard.coalesced != nil }

    /// 连接 / 断开通知；按键栏模式改动走 UserDefaults 通知。
    static let changeNotifications: [Notification.Name] = [
        .GCKeyboardDidConnect, .GCKeyboardDidDisconnect, UserDefaults.didChangeNotification,
    ]
}
