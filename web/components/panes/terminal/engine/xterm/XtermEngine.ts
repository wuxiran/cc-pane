// xterm.js 引擎：把收口前散落在 useTerminalInstanceInit / 各 helper 里的 xterm 用法
// 原样搬进来，逐项对应 TerminalEngine 接口。行为红线：addon 装载顺序、构造选项与
// 默认值、open 后的滚轮补发挂载、dispose 顺序都与收口前逐行一致。
//
// 装载顺序（与收口前相同，由调用方按此顺序触发）：
//   constructor: new Terminal → FitAddon → SerializeAddon
//   open():      term.open → TUI 滚轮补发
//   enableUnicode11(): Unicode11Addon + activeVersion="11"
//   createRendererController(): WebGL / DOM 控制器（WebglAddon 由控制器按需装卸）
//   attachInlineImages(): addon-image（独立懒加载，按设置门控）
//
// 逃生口：`raw` 暴露底层 xterm Terminal。仅限 engine/xterm/ 目录内部使用
// （渲染器控制器、诊断台）；应用层需要新能力时应扩 TerminalEngine 接口，而不是取 raw。
import type { Terminal } from "@xterm/xterm";
import type { FitAddon } from "@xterm/addon-fit";
import type { SerializeAddon } from "@/lib/vendor/xterm-serialize/SerializeAddon";
import type {
  TerminalBufferNamespace,
  TerminalCellSize,
  TerminalCsiHandler,
  TerminalCsiIdentifier,
  TerminalDisposable,
  TerminalEngine,
  TerminalEngineCapabilities,
  TerminalEngineCreateOptions,
  TerminalEngineOptions,
  TerminalFitter,
  TerminalInlineImageOptions,
  TerminalLinkProvider,
  TerminalOscHandler,
  TerminalRendererController,
  TerminalRendererControllerOptions,
} from "../types";
import type { XtermRuntime } from "./xtermRuntime";
import { attachTerminalTuiWheelMultiplier } from "./terminalTuiWheelMultiplier";
import { attachTerminalImageAddon } from "./terminalImageAddon";
import { serializeTerminalSnapshot } from "./terminalSnapshotModes";
import { readXtermCellSize, remeasureXtermCharSize } from "./xtermInternals";

export const XTERM_ENGINE_CAPABILITIES: Readonly<TerminalEngineCapabilities> = Object.freeze({
  gpuRenderer: true,
  inlineImages: true,
  serialize: true,
  linkProvider: true,
  hyperlinks: true,
  parserHooks: true,
  // 未接入 @xterm/addon-search：声明为不支持，UI 不出搜索入口。
  search: false,
  selection: true,
  unicode11: true,
  inputFallback: true,
});

function isWindowsPlatform(): boolean {
  return navigator.platform.startsWith("Win");
}

export class XtermEngine implements TerminalEngine {
  readonly kind = "xterm" as const;
  readonly capabilities = XTERM_ENGINE_CAPABILITIES;
  /** 逃生口：底层 xterm 实例。见文件头说明，仅限 engine/xterm/ 内部。 */
  readonly raw: Terminal;
  private readonly runtime: XtermRuntime;
  private readonly fitAddon: FitAddon;
  private readonly serializeAddon: SerializeAddon;

  constructor(runtime: XtermRuntime, options: TerminalEngineCreateOptions) {
    this.runtime = runtime;
    const buildNumber = options.windowsConptyBuildNumber ?? 0;
    this.raw = new runtime.Terminal({
      allowProposedApi: true,
      // 无条件常量化：若随壁纸设置开关，切壁纸就得重建终端（渲染生命周期红线）。
      // 恒开后开关壁纸只改主题 alpha；代价是不透明时的微小合成开销。
      allowTransparency: true,
      cursorBlink: options.cursorBlink,
      cursorStyle: options.cursorStyle,
      fastScrollSensitivity: 5,
      fontSize: options.fontSize,
      // F7.1：xterm 按背景动态把跌破阈值的文字色推离背景，达标颜色保持原样——
      // 浅色主题下大量 ANSI 色（亮黄/亮青/亮白等）本就不可读，全靠此项兜底。
      // 阈值真源在 terminalContrast.ts，配套审计单测防止被调低或误删。
      minimumContrastRatio: options.minimumContrastRatio,
      rescaleOverlappingGlyphs: true,
      smoothScrollDuration: 0,
      scrollback: options.scrollback,
      fontFamily: options.fontFamily,
      ...(isWindowsPlatform() && buildNumber && buildNumber > 0 && {
        windowsPty: {
          backend: "conpty" as const,
          buildNumber,
        },
      }),
      theme: options.theme, linkHandler: options.osc8LinkHandler,
    });
    this.fitAddon = new runtime.FitAddon();
    this.raw.loadAddon(this.fitAddon);
    // 休眠（Tier2）时把整个缓冲序列化成 VT 字符串（含全部 scrollback 与颜色）。
    this.serializeAddon = new runtime.SerializeAddon();
    this.raw.loadAddon(this.serializeAddon);
  }

  // ---- 几何 ----
  get cols(): number { return this.raw.cols; }
  get rows(): number { return this.raw.rows; }
  resize(cols: number, rows: number): void { this.raw.resize(cols, rows); }
  /** FitAddon 实例本身（结构上即 TerminalFitter），身份稳定。 */
  get fitter(): TerminalFitter { return this.fitAddon; }
  getCellSize(): TerminalCellSize | null { return readXtermCellSize(this.raw); }
  remeasureCellSize(): boolean { return remeasureXtermCharSize(this.raw); }

  // ---- DOM ----
  open(host: HTMLElement): void {
    this.raw.open(host);
    // 给开了鼠标上报的全屏 TUI 补足滚轮距离（xterm 会抑制小像素增量）。
    // 走官方钩子而不是自己挂监听——理由见 terminalTuiWheelMultiplier.ts。
    attachTerminalTuiWheelMultiplier(this.raw);
  }
  get element(): HTMLElement | undefined { return this.raw.element; }
  get textarea(): HTMLTextAreaElement | undefined { return this.raw.textarea; }
  focus(): void { this.raw.focus(); }

  // ---- 选项 ----
  /** xterm 的 options 对象本身：逐键赋值走 xterm 自己的 setter，语义不变。 */
  get options(): TerminalEngineOptions { return this.raw.options as TerminalEngineOptions; }
  enableUnicode11(): void {
    // Use Unicode 11 widths so CJK and emoji render correctly.
    const unicode11 = new this.runtime.Unicode11Addon();
    this.raw.loadAddon(unicode11);
    this.raw.unicode.activeVersion = "11";
  }

  // ---- 输出 ----
  write(data: string | Uint8Array, callback?: () => void): void { this.raw.write(data, callback); }
  writeln(data: string | Uint8Array, callback?: () => void): void { this.raw.writeln(data, callback); }
  refresh(start: number, end: number): void { this.raw.refresh(start, end); }
  reset(): void { this.raw.reset(); }
  clear(): void { this.raw.clear(); }
  scrollToBottom(): void { this.raw.scrollToBottom(); }
  scrollToLine(line: number): void { this.raw.scrollToLine(line); }

  // ---- 输入 ----
  readonly onData = (listener: (data: string) => void): TerminalDisposable => this.raw.onData(listener);
  input(data: string, wasUserInput?: boolean): void { this.raw.input(data, wasUserInput); }
  paste(text: string): void { this.raw.paste(text); }
  attachCustomKeyEventHandler(handler: (event: KeyboardEvent) => boolean): void {
    this.raw.attachCustomKeyEventHandler(handler);
  }

  // ---- 渲染 / 解析事件 ----
  readonly onRender = (listener: (event: { start: number; end: number }) => void): TerminalDisposable =>
    this.raw.onRender(listener);
  readonly onWriteParsed = (listener: (event: void) => void): TerminalDisposable =>
    this.raw.onWriteParsed(listener);

  // ---- 缓冲读取 ----
  get buffer(): TerminalBufferNamespace { return this.raw.buffer; }

  // ---- 选区 ----
  getSelection(): string { return this.raw.getSelection(); }
  clearSelection(): void { this.raw.clearSelection(); }
  selectAll(): void { this.raw.selectAll(); }

  // ---- 解析钩子 ----
  onCsi(id: TerminalCsiIdentifier, handler: TerminalCsiHandler): TerminalDisposable {
    return this.raw.parser.registerCsiHandler(id, handler);
  }
  onOsc(code: number, handler: TerminalOscHandler): TerminalDisposable {
    return this.raw.parser.registerOscHandler(code, handler);
  }

  // ---- 链接 ----
  registerLinkProvider(provider: TerminalLinkProvider): TerminalDisposable {
    return this.raw.registerLinkProvider(provider);
  }

  // ---- 快照 ----
  snapshot(): string {
    return serializeTerminalSnapshot(this.raw, this.serializeAddon);
  }

  // ---- 渲染器 / 增强 ----
  createRendererController(options: TerminalRendererControllerOptions): TerminalRendererController {
    return this.runtime.createTerminalRendererController({ term: this.raw, ...options });
  }
  async attachInlineImages(options: TerminalInlineImageOptions): Promise<void> {
    // addon 随 term.dispose() 销毁（见 terminalImageAddon.ts），无需另持引用。
    await attachTerminalImageAddon({ term: this.raw, ...options });
  }

  dispose(): void {
    try {
      this.fitAddon.dispose();
    } catch {
      // Safe to ignore if the addon is already detached from the DOM.
    }
    try {
      this.raw.dispose();
    } catch {
      // Safe to ignore if xterm was already detached from the DOM.
    }
  }
}
