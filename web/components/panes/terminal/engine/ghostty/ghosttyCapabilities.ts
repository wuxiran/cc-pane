// ghostty 实验引擎的能力声明（诚实口径：没接通 / 不支持的一律 false，UI 据此隐藏入口）。
// 前十项与 TerminalEngine 接口草案（refactor/terminal-engine-interface 的
// engine/types.ts TerminalEngineCapabilities）同名同义，接口合入后直接映射；
// 其后是 ghostty 特有的补充说明项，供设置页 / 文档展示限制。
// 依据：ghostty-web 0.4.0 源码 + engine/ghostty 下的真 WASM 单测 + dev 对照台实测。

export interface GhosttyCapabilityMatrix {
  /** WebGL 渲染器：ghostty-web 只有 Canvas2D（rendererMode 设置对它无意义）。 */
  gpuRenderer: boolean;
  /** 内联图片（OSC 1337 / SIXEL / kitty graphics）：WASM 构建未带图片协议。 */
  inlineImages: boolean;
  /** 全量 VT 快照：由 ghosttyAnsiSnapshot 从 cell 网格重编码（不含终端模式，见该文件）。 */
  serialize: boolean;
  /** 文本链接识别器（本地路径 / localhost 预览）：ghostty-web 有同名 API，尚未接入应用的 provider。 */
  linkProvider: boolean;
  /** OSC 8 超链接点击（应用的 osc8LinkHandler）：ghostty-web 自带 OSC8 识别但未接应用回调。 */
  hyperlinks: boolean;
  /** CSI / OSC 解析钩子：VtSequenceHooks 在 WASM 之前流式拦截，仅支持同步处理器。 */
  parserHooks: boolean;
  /** 缓冲区搜索：无。 */
  search: boolean;
  /** 选区与复制（ghostty-web SelectionManager）。 */
  selection: boolean;
  /** Unicode 11 宽度表开关：不需要——libghostty-vt 内置字素簇宽度（ZWJ / 国旗 / 肤色比 xterm 更准），enableUnicode11 为 no-op。 */
  unicode11: boolean;
  /** 隐藏 textarea 输入面：ghostty-web 用 contenteditable 容器收键盘与 IME，应用的 textarea IME 守卫挂不上。 */
  imeTextarea: boolean;

  /** IME 行内预编辑：只在 compositionend 上屏，无预编辑显示，候选窗位置不跟随光标。 */
  imeInlineComposition: boolean;
  /** 滚轮鼠标上报：ghostty-web 不转发，由 ghosttyMouseWheel 补齐（DECSET 1000/1002/1003 + 1006）。 */
  mouseWheelReporting: boolean;
  /** 点击 / 拖拽鼠标上报：未补。 */
  mouseButtonReporting: boolean;
  /** 运行时改主题：ghostty-web 主题在构造期写进 WASM 配置，open 之后改不生效（需重建终端）。 */
  liveThemeChange: boolean;
  /** 运行时改字号 / 字体：支持（options 代理触发重测量）。 */
  liveFontChange: boolean;
  /** 回滚滚动时继续输出会被拉回底部（ghostty-web write 内无条件 scrollToBottom）。 */
  scrollbackStaysPinnedDuringOutput: boolean;
  /** 写入在调用栈内同步解析：大块突发输出会阻塞主线程（4MB ≈ 200ms），xterm 是分片异步解析。 */
  asyncParsing: boolean;
}

export const GHOSTTY_CAPABILITIES: Readonly<GhosttyCapabilityMatrix> = Object.freeze({
  gpuRenderer: false,
  inlineImages: false,
  serialize: true,
  linkProvider: false,
  hyperlinks: false,
  parserHooks: true,
  search: false,
  selection: true,
  unicode11: false,
  imeTextarea: false,
  imeInlineComposition: false,
  mouseWheelReporting: true,
  mouseButtonReporting: false,
  liveThemeChange: false,
  liveFontChange: true,
  scrollbackStaysPinnedDuringOutput: false,
  asyncParsing: false,
});
