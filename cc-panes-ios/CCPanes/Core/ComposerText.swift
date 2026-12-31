import Observation

/// 输入框里正在打的文字。放在引用对象里，只有输入栏自己读它：每敲一个字只重画输入栏，
/// 不会带着整页（终端列表 / 对话消息）一起重算。**页面的 body 里不要读 `text`。**
@MainActor @Observable
final class ComposerText {
    var text: String

    init(_ text: String = "") { self.text = text }
}
