// ghostty 引擎的总开关。
//
// 0.13.13 用的 ghostty-web 0.4.0 在终端改列宽后可能陷入死循环（上游 coder/ghostty-web#240、
// #186），发生在 WASM 内部、占住主线程，JS 侧拦不住，整个窗口会卡死。
// 现在锁定的预发布版已换成修好的内核，复现用例和 Chrome 里都不再卡；在应用的 WKWebView /
// WebView2 窗口里实际用过一段时间后再改回 true。
//
// 关闭时：新建终端一律用 xterm，设置里不显示引擎选项；用户存下的 "ghostty" 不改写。
export const GHOSTTY_ENGINE_ENABLED: boolean = false;
