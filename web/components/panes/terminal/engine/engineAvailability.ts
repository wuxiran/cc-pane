// ghostty 引擎的总开关。
//
// ghostty-web 0.4.0 自带的 libghostty-vt 在终端改列宽后可能陷入死循环（上游
// coder/ghostty-web#240、#186），发生在 WASM 内部、占住主线程，JS 侧拦不住，整个窗口会卡死。
// 升级到修好的内核并在真实窗口里验证过之后再改回 true。
//
// 关闭时：新建终端一律用 xterm，设置里不显示引擎选项；用户存下的 "ghostty" 不改写。
export const GHOSTTY_ENGINE_ENABLED: boolean = false;
