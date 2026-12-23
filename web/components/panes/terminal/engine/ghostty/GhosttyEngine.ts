// ghostty 实验引擎：ghostty-web Terminal（libghostty-vt WASM 解析 + Canvas2D 渲染 +
// 键盘 / IME / 选区）到 TerminalEngine 接口的映射，外加 ghostty-web 缺的那几块：
//   - parser 钩子（VtSequenceHooks，在 WASM 之前流式拦截 CSI / OSC）；
//   - xterm 口径的 buffer 读取（ghosttyBuffer）与全量 ANSI 快照（ghosttyAnsiSnapshot）；
//   - 每终端独立 WASM 实例（见 GhosttyRuntime.createGhostty）；
//   - 滚轮鼠标上报、bracketed paste、xterm 语义的自定义按键处理器、ConPTY 行数增长补偿。
// 不支持的能力见 ghosttyCapabilities.ts（应用据 capabilities 隐藏入口）。
import type { FitAddon, ITheme, Terminal } from "ghostty-web";
import type {
  TerminalBufferNamespace,
  TerminalCellSize,
  TerminalCsiHandler,
  TerminalCsiIdentifier,
  TerminalDisposable,
  TerminalEngine,
  TerminalEngineCreateOptions,
  TerminalEngineOptions,
  TerminalFitter,
  TerminalInlineImageOptions,
  TerminalLinkProvider,
  TerminalOscHandler,
  TerminalRendererController,
  TerminalRendererControllerOptions,
} from "../types";
import type { GhosttyRuntime } from "./ghosttyRuntime";
import { GHOSTTY_ENGINE_CAPABILITIES } from "./ghosttyCapabilities";
import { createGhosttyBufferNamespace } from "./ghosttyBuffer";
import { defaultsFromColors, serializeDecModes, serializeGridToAnsi } from "./ghosttyAnsiSnapshot";
import { createGhosttyEngineOptions, createGhosttyRendererController, Emitter } from "./ghosttyEngineParts";
import { feedThroughHooks } from "./ghosttyVtCore";
import { encodeWheelReport } from "./ghosttyMouseWheel";
import { isConptyHost, resizeLikeConpty } from "./ghosttyConptyResize";
import { scrollbackLinesToBytes } from "./ghosttyScrollback";
import type { GridSource } from "./ghosttyGrid";
import { VtSequenceHooks } from "./vtSequenceHooks";
import { GhosttyWriteQueue } from "./ghosttyWriteQueue";
import { installFrameCache } from "./ghosttyFrameCache";
import { writeKeepingViewport } from "./ghosttyScrollAnchor";
import { encodeXtermCompatibleKey, localScrollDirection } from "./ghosttyKeys";
import { installBlockGlyphs } from "./ghosttyBlockGlyphs";
import { installFontMetrics } from "./ghosttyFontMetrics";
import { attachGhosttyTextInput, type GhosttyTextInput } from "./ghosttyTextInput";

const NOOP_DISPOSABLE: TerminalDisposable = { dispose() {} };
const IS_MAC = typeof navigator !== "undefined" && navigator.platform.startsWith("Mac");

/** ghostty-web 选区管理器的私有字段。 */
interface SelectionManagerInternals {
  /** 每次松开鼠标都写系统剪贴板，单击也会写入点中的那一格，冲掉用户刚复制的图片。 */
  copyToClipboard?(text: string): Promise<void>;
  /** 右键时借用 textarea 弹系统菜单；应用有自己的右键菜单。 */
  boundContextMenuHandler?: ((event: MouseEvent) => void) | null;
}

/** 应用的处理器可能返回 Promise（xterm 会暂停解析等它）；这里无法等待，按「已处理」算，防止 WASM 再应答一次。 */
function syncHandler<T>(handler: (arg: T) => boolean | Promise<boolean>): (arg: T) => boolean {
  return (arg) => {
    const result = handler(arg);
    return typeof result === "boolean" ? result : true;
  };
}

export class GhosttyEngine implements TerminalEngine {
  readonly kind = "ghostty" as const;
  readonly capabilities = GHOSTTY_ENGINE_CAPABILITIES;
  /** 逃生口：底层 ghostty-web Terminal。仅限 engine/ghostty/ 内部与诊断台。 */
  readonly raw: Terminal;
  readonly hooks = new VtSequenceHooks();
  readonly buffer: TerminalBufferNamespace;
  readonly options: TerminalEngineOptions;
  /** 身份稳定（应用会缓存它）；fit 走本类 resize 以套上 ConPTY 补偿。 */
  readonly fitter: TerminalFitter;
  private readonly fitAddon: FitAddon;
  private readonly decoder = new TextDecoder();
  private readonly conpty: boolean;
  private readonly renderEmitter = new Emitter<{ start: number; end: number }>();
  private readonly writeParsedEmitter = new Emitter<void>();
  private readonly cleanups: (() => void)[] = [];
  private readonly writeQueue = new GhosttyWriteQueue({
    sink: (data) => {
      this.parsing = true;
      try {
        writeKeepingViewport(this.raw, () =>
          feedThroughHooks(this.hooks, this.decoder, data, (chunk) => this.raw.write(chunk)));
      } finally {
        this.parsing = false;
      }
      this.generationCounter++;
      this.scheduleRenderEvent();
    },
    onParsed: () => this.writeParsedEmitter.fire(),
  });
  private root: HTMLElement | null = null;
  private textInput: GhosttyTextInput | null = null;
  private refreshPixelRatio: () => boolean = () => false;
  private appKeyHandler: ((event: KeyboardEvent) => boolean) | null = null;
  private generationCounter = 0;
  private renderScheduled = false;
  private parsing = false;
  private disposed = false;

  constructor(runtime: GhosttyRuntime, options: TerminalEngineCreateOptions) {
    this.conpty = isConptyHost(options.windowsConptyBuildNumber);
    this.raw = new runtime.module.Terminal({
      fontSize: options.fontSize,
      fontFamily: options.fontFamily,
      cursorStyle: options.cursorStyle,
      cursorBlink: options.cursorBlink,
      theme: options.theme as ITheme,
      // 与 XtermEngine 一致恒开：壁纸透明只改主题 alpha，不必重建终端。
      allowTransparency: true,
      smoothScrollDuration: 0,
      scrollback: scrollbackLinesToBytes(options.scrollback, 120),
      ghostty: runtime.createGhosttySync(),
    });
    // 换行统一成回车（xterm 口径），否则多行粘贴在 shell 里收到的是 Ctrl+J。
    const rawPaste = this.raw.paste.bind(this.raw);
    (this.raw as { paste(text: string): void }).paste = (text) => rawPaste(text.replace(/\r?\n/g, "\r"));
    // 用户输入时回到底部（xterm scrollOnUserInput）；解析期间的 onData 是仿真器应答，不算。
    this.raw.onData(() => {
      if (!this.parsing) this.raw.scrollToBottom();
    });
    this.fitAddon = new runtime.module.FitAddon();
    this.raw.loadAddon(this.fitAddon);
    this.buffer = createGhosttyBufferNamespace({
      grid: () => this.grid,
      scrollOffset: () => this.raw.getViewportY?.() ?? 0,
      generation: () => this.generationCounter,
    });
    this.options = createGhosttyEngineOptions(this.raw);
    this.fitter = {
      fit: () => {
        if (this.refreshPixelRatio()) this.refresh(0, this.rows - 1);
        const proposed = this.fitAddon.proposeDimensions();
        if (proposed) this.resize(proposed.cols, proposed.rows);
      },
      proposeDimensions: () => this.fitAddon.proposeDimensions(),
    };
  }

  private get grid(): GridSource | null {
    return (this.raw.wasmTerm as unknown as GridSource | undefined) ?? null;
  }

  // ---- 几何 ----
  get cols(): number { return this.raw.cols; }
  get rows(): number { return this.raw.rows; }
  resize(cols: number, rows: number): void {
    if (this.disposed || !this.raw.wasmTerm || (cols === this.cols && rows === this.rows)) return;
    this.writeQueue.flushSync();
    this.generationCounter++;
    if (!this.conpty) {
      this.raw.resize(cols, rows);
      return;
    }
    const wasm = this.raw.wasmTerm;
    resizeLikeConpty(
      {
        get cols() { return wasm.cols; },
        get rows() { return wasm.rows; },
        isAlternateScreen: () => wasm.isAlternateScreen(),
        scrollbackLength: () => wasm.getScrollbackLength(),
        cursor: () => wasm.getCursor(),
        resize: (c, r) => this.raw.resize(c, r),
        writeRaw: (data) => this.raw.write(data),
      },
      cols,
      rows,
    );
  }
  getCellSize(): TerminalCellSize | null {
    const metrics = this.raw.renderer?.getMetrics();
    return metrics && metrics.width > 0 && metrics.height > 0 ? { width: metrics.width, height: metrics.height } : null;
  }
  remeasureCellSize(): boolean {
    const renderer = this.raw.renderer;
    if (!renderer) return false;
    renderer.remeasureFont();
    this.refresh(0, this.rows - 1);
    return true;
  }

  // ---- DOM ----
  open(host: HTMLElement): void {
    // ghostty-web 会在传入的元素上留下属性和摘不掉的监听；给它一个随引擎销毁的子容器，
    // 同一个 host 之后换回 xterm 时不受影响。
    const root = host.ownerDocument.createElement("div");
    root.className = "cc-ghostty-root";
    root.style.cssText = "position:relative;width:100%;height:100%;overflow:hidden";
    host.appendChild(root);
    this.root = root;
    // open() 末尾会抢焦点；焦点由应用决定（与 xterm 一致），且只能落在 textarea 上。
    (this.raw as { focus(): void }).focus = () => this.focus();
    this.raw.open(root);
    if (this.raw.renderer) {
      this.refreshPixelRatio = installFontMetrics(this.raw.renderer).refreshPixelRatio;
      installFrameCache(this.raw.renderer);
      installBlockGlyphs(this.raw.renderer);
    }
    this.raw.attachCustomKeyEventHandler((event) => this.handleKey(event));
    this.attachTextInput(root);
    this.raw.attachCustomWheelEventHandler((event) => this.handleWheel(event));
    const element = this.raw.element;
    if (element) {
      // ghostty-web 自己的 paste 处理不做 bracketed paste（多行粘贴会被 TUI 逐行提交）；
      // 捕获阶段接管，改走 paste()（按模式包 ESC[200~ … ESC[201~）。
      // 焦点在 textarea 时由应用的粘贴处理接管（图片 / 文件路径），这里只兜底其余目标。
      const onPaste = (event: ClipboardEvent) => {
        if (event.target === this.raw.textarea) return;
        const text = event.clipboardData?.getData("text/plain");
        event.preventDefault();
        event.stopPropagation();
        if (text) this.paste(text);
      };
      // 系统菜单 / ⌘C 触发的原生复制：选区画在 canvas 上，浏览器自己取不到。
      const onCopy = (event: ClipboardEvent) => {
        const text = this.getSelection();
        if (!text || !event.clipboardData) return;
        event.clipboardData.setData("text/plain", text);
        event.preventDefault();
      };
      element.addEventListener("paste", onPaste, true);
      element.addEventListener("copy", onCopy);
      this.cleanups.push(() => {
        element.removeEventListener("paste", onPaste, true);
        element.removeEventListener("copy", onCopy);
      });
    }
  }
  get element(): HTMLElement | undefined { return this.raw.element; }
  get textarea(): HTMLTextAreaElement | undefined { return this.raw.textarea; }
  focus(): void { this.textInput?.focus(); }

  private attachTextInput(root: HTMLElement): void {
    const { textarea, renderer } = this.raw;
    if (!textarea || !renderer) return;
    const { selectionManager } = this.raw as unknown as { selectionManager?: SelectionManagerInternals };
    if (selectionManager) {
      selectionManager.copyToClipboard = async () => {};
      const onContextMenu = selectionManager.boundContextMenuHandler;
      if (onContextMenu) renderer.getCanvas().removeEventListener("contextmenu", onContextMenu);
    }
    this.textInput = attachGhosttyTextInput({
      root,
      textarea,
      getCell: () => this.getCellSize(),
      getCursor: () => {
        const cursor = this.raw.wasmTerm?.getCursor() ?? { x: 0, y: 0 };
        return { x: cursor.x, y: cursor.y + Math.floor(this.raw.getViewportY()) };
      },
      getStyle: () => ({
        fontSize: this.options.fontSize ?? 12,
        fontFamily: this.options.fontFamily ?? "monospace",
        background: this.options.theme?.background ?? "transparent",
        foreground: this.options.theme?.foreground ?? "inherit",
      }),
      send: (text) => this.raw.input(text, true),
      onCompositionStart: () => this.raw.scrollToBottom(),
    });
    this.cleanups.push(() => this.textInput?.dispose());
  }
  /** libghostty-vt 内置字素簇宽度，无需切表。 */
  enableUnicode11(): void {}

  // ---- 输出 ----
  /** 分时间片解析（见 ghosttyWriteQueue）；回调在解析完成后的微任务里触发，不依赖 rAF。 */
  write(data: string | Uint8Array, callback?: () => void): void {
    if (this.disposed) return;
    this.writeQueue.write(data, callback);
  }
  writeln(data: string | Uint8Array, callback?: () => void): void {
    this.write(typeof data === "string" ? `${data}\r\n` : new Uint8Array([...data, 13, 10]), callback);
  }
  refresh(start: number, end: number): void {
    const wasm = this.raw.wasmTerm;
    if (this.disposed || !wasm || !this.raw.renderer) return;
    this.raw.renderer.render(wasm, true, this.raw.getViewportY(), this.raw);
    this.renderEmitter.fire({ start: Math.max(0, start), end: Math.min(this.rows - 1, end) });
  }
  /** RIS + 清回滚。不调 ghostty-web reset()：它在同一 WASM 实例里 free + 重建终端，会读到残留内存。 */
  reset(): void {
    this.writeQueue.flushSync();
    this.hooks.reset();
    this.generationCounter++;
    this.raw.write("\x1bc\x1b[3J");
  }
  /** 清回滚并把当前行顶到首行（与 xterm clear() 的可见效果对齐）。 */
  clear(): void {
    const wasm = this.raw.wasmTerm;
    if (!wasm) return;
    this.writeQueue.flushSync();
    const cursorY = wasm.getCursor().y;
    this.generationCounter++;
    this.raw.write(cursorY > 0 ? `\x1b[${cursorY}S\x1b[1;${wasm.getCursor().x + 1}H\x1b[3J` : "\x1b[3J");
  }
  scrollToBottom(): void { this.raw.scrollToBottom(); }
  /** xterm 行号（0 = 最旧回滚行）→ ghostty-web 的「距底部行数」。 */
  scrollToLine(line: number): void {
    this.raw.scrollToLine(Math.max(0, this.buffer.active.baseY - line));
  }

  // ---- 输入 ----
  readonly onData = (listener: (data: string) => void): TerminalDisposable => this.raw.onData(listener);
  input(data: string, wasUserInput?: boolean): void { this.raw.input(data, wasUserInput); }
  paste(text: string): void { this.raw.paste(text); }
  /**
   * xterm 语义：处理器返回 false = 引擎不处理该键（也不 preventDefault，交给应用快捷键）。
   */
  attachCustomKeyEventHandler(handler: (event: KeyboardEvent) => boolean): void {
    this.appKeyHandler = handler;
  }
  /** ghostty-web 语义（与 xterm 相反）：返回 true = 它不再处理该键，并 preventDefault。 */
  private handleKey(event: KeyboardEvent): boolean {
    if (this.appKeyHandler && !this.appKeyHandler(event)) {
      Object.defineProperty(event, "preventDefault", { value: () => {}, configurable: true });
      return true;
    }
    const direction = localScrollDirection(event);
    if (direction !== 0) {
      this.raw.scrollLines(direction * Math.max(1, this.rows - 1));
      return true;
    }
    const encoded = encodeXtermCompatibleKey(event, {
      applicationCursor: this.raw.wasmTerm?.getMode(1, false) ?? false,
      isMac: IS_MAC,
    });
    if (encoded === null) return false;
    if (encoded) this.raw.input(encoded, true);
    return true;
  }

  // ---- 渲染 / 解析事件 ----
  readonly onRender = (listener: (event: { start: number; end: number }) => void): TerminalDisposable =>
    this.renderEmitter.on(listener);
  readonly onWriteParsed = (listener: (event: void) => void): TerminalDisposable => this.writeParsedEmitter.on(listener);

  // ---- 选区 ----
  /** 单击留下的零长度选区不算选中（ghostty-web 会返回点中的那一格，Ctrl+C 就成了复制而不是中断）。 */
  getSelection(): string { return this.raw.hasSelection() ? this.raw.getSelection() : ""; }
  clearSelection(): void { this.raw.clearSelection(); }
  selectAll(): void { this.raw.selectAll(); }

  // ---- 解析钩子 ----
  onCsi(id: TerminalCsiIdentifier, handler: TerminalCsiHandler): TerminalDisposable {
    return this.hooks.registerCsiHandler(id, syncHandler(handler));
  }
  onOsc(code: number, handler: TerminalOscHandler): TerminalDisposable {
    return this.hooks.registerOscHandler(code, syncHandler(handler));
  }

  // ---- 链接（capabilities.linkProvider=false：暂不接入） ----
  registerLinkProvider(_provider: TerminalLinkProvider): TerminalDisposable { return NOOP_DISPOSABLE; }

  // ---- 快照 ----
  snapshot(): string {
    const wasm = this.raw.wasmTerm;
    if (!wasm) return "";
    this.writeQueue.flushSync();
    wasm.update(); // getColors() 读的是 render state，需先同步
    return (
      serializeGridToAnsi(wasm as unknown as GridSource, { defaults: defaultsFromColors(wasm.getColors()) }) +
      serializeDecModes((mode) => wasm.getMode(mode, false))
    );
  }

  // ---- 渲染器 / 增强 ----
  createRendererController(options: TerminalRendererControllerOptions): TerminalRendererController {
    return createGhosttyRendererController(() => this.refresh(0, this.rows - 1), options);
  }
  /** capabilities.inlineImages=false：调用方本应据此跳过；被调用时安静地什么都不做。 */
  async attachInlineImages(options: TerminalInlineImageOptions): Promise<void> {
    options.debugLog("ghostty.inline-images.unsupported", {});
  }

  /** 应用开启鼠标跟踪时把滚轮转成鼠标上报；返回 true 表示已接管。 */
  handleWheel(event: Pick<WheelEvent, "deltaY" | "clientX" | "clientY">): boolean {
    const wasm = this.raw.wasmTerm;
    const canvas = this.raw.renderer?.getCanvas();
    const metrics = this.raw.renderer?.getMetrics();
    if (!wasm || !canvas || !metrics || metrics.width === 0 || metrics.height === 0) return false;
    const rect = canvas.getBoundingClientRect();
    const col = Math.min(this.cols - 1, Math.floor((event.clientX - rect.left) / metrics.width));
    const row = Math.min(this.rows - 1, Math.floor((event.clientY - rect.top) / metrics.height));
    const report = encodeWheelReport(event.deltaY, col, row, (mode) => wasm.getMode(mode, false));
    if (!report) return false;
    this.raw.input(report, true);
    return true;
  }

  private scheduleRenderEvent(): void {
    if (this.renderScheduled || typeof requestAnimationFrame === "undefined") return;
    this.renderScheduled = true;
    requestAnimationFrame(() => {
      this.renderScheduled = false;
      if (this.disposed) return;
      this.textInput?.sync();
      this.renderEmitter.fire({ start: 0, end: Math.max(0, this.rows - 1) });
    });
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.writeQueue.dispose();
    while (this.cleanups.length > 0) this.cleanups.pop()?.();
    this.renderEmitter.clear();
    this.writeParsedEmitter.clear();
    try {
      this.raw.dispose();
    } catch {
      // 已脱离 DOM 时 ghostty-web 可能抛错，忽略。
    }
    this.root?.remove();
  }
}
