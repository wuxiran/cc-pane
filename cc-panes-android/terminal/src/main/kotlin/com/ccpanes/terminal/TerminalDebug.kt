package com.ccpanes.terminal

/**
 * 调试开关（对应 iOS 的 DEBUG 启动参数），由 `:app` 在调试构建里按需设置；默认全关。
 */
object TerminalDebug {
    /** `-mockMirror YES`：样例布局里的会话不连 WS，直接把样例输出写进终端（离线截图 / UI 调试）。 */
    @Volatile var mockMirror: Boolean = false

    /** `-mockTermCols N`：模拟电脑端 N 列的宽 PTY（含窗口内 resize），验证镜像不折行 / 不错位。 */
    @Volatile var mockTermCols: Int = 0

    /** `-mockTermResizeAfter S`：S 秒后模拟电脑端把 PTY 改成 60% 宽（尺寸随输出下发）。 */
    @Volatile var mockTermResizeAfterSeconds: Double = 0.0

    /** `-fitOnOpen YES`：连上后自动打开「适配本机尺寸」（无界面验证用）。 */
    @Volatile var fitOnOpen: Boolean = false

    /** `-terminalFocus YES`：进页即弹键盘（截图验证按键栏）。 */
    @Volatile var terminalFocus: Boolean = false
}
