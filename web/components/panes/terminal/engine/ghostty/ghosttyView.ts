// 带渲染的 ghostty 终端视图：ghostty-web Terminal（libghostty-vt WASM 解析 + Canvas2D
// 渲染 + 键盘 / IME / 选区）外面包一层本应用需要的东西：
//   - xterm.js 口径的 parser 钩子（registerCsiHandler / registerOscHandler），
//     使 terminalParserHandlers.ts 这类按 xterm API 写的应答逻辑可原样复用；
//   - cell 级网格读取 / 文本快照（ghosttyGrid.ts）；
//   - 每终端独立 WASM 实例（见 GhosttyRuntime.createGhostty）。
// TerminalEngine 接口落地后，GhosttyEngine 只是本类到接口的薄映射。
import type { FitAddon, ITerminalOptions, ITheme, Terminal } from "ghostty-web";
import { loadGhosttyRuntime, type GhosttyRuntime } from "./ghosttyRuntime";
import { snapshotGrid, type GridSource, type GridTextSnapshot } from "./ghosttyGrid";
import { feedThroughHooks, type TerminalWriteData } from "./ghosttyVtCore";
import { defaultsFromColors, serializeGridToAnsi } from "./ghosttyAnsiSnapshot";
import { encodeWheelReport } from "./ghosttyMouseWheel";
import { scrollbackLinesToBytes } from "./ghosttyScrollback";
import {
  VtSequenceHooks,
  type CsiHandler,
  type CsiHandlerId,
  type HookDisposable,
  type OscHandler,
} from "./vtSequenceHooks";

export interface GhosttyViewOptions {
  cols?: number;
  rows?: number;
  fontSize?: number;
  fontFamily?: string;
  theme?: ITheme;
  /** 回滚行数（xterm 口径），内部换算成 libghostty-vt 的字节上限。 */
  scrollback?: number;
  cursorBlink?: boolean;
  cursorStyle?: "block" | "underline" | "bar";
  /** 测试 / 基准注入运行时；缺省走懒加载缓存。 */
  runtime?: GhosttyRuntime;
}

/** xterm.js `term.parser` 的子集。 */
export interface GhosttyParserFacade {
  registerCsiHandler(id: CsiHandlerId, handler: CsiHandler): HookDisposable;
  registerOscHandler(ident: number, handler: OscHandler): HookDisposable;
}

export class GhosttyView {
  readonly hooks = new VtSequenceHooks();
  readonly parser: GhosttyParserFacade;
  private readonly decoder = new TextDecoder();
  private disposed = false;

  private constructor(
    readonly terminal: Terminal,
    private readonly fitAddon: FitAddon,
    readonly runtime: GhosttyRuntime,
  ) {
    this.parser = {
      registerCsiHandler: (id, handler) => this.hooks.registerCsiHandler(id, handler),
      registerOscHandler: (ident, handler) => this.hooks.registerOscHandler(ident, handler),
    };
  }

  static async create(container: HTMLElement, options: GhosttyViewOptions = {}): Promise<GhosttyView> {
    const runtime = options.runtime ?? (await loadGhosttyRuntime());
    const ghostty = await runtime.createGhostty();
    const terminalOptions: ITerminalOptions = {
      cols: options.cols,
      rows: options.rows,
      fontSize: options.fontSize,
      fontFamily: options.fontFamily,
      theme: options.theme,
      scrollback: scrollbackLinesToBytes(options.scrollback ?? 10_000, options.cols ?? 80),
      cursorBlink: options.cursorBlink,
      cursorStyle: options.cursorStyle,
      ghostty,
    };
    const terminal = new runtime.module.Terminal(terminalOptions);
    const fitAddon = new runtime.module.FitAddon();
    terminal.loadAddon(fitAddon);
    terminal.open(container);
    const view = new GhosttyView(terminal, fitAddon, runtime);
    terminal.attachCustomWheelEventHandler((event) => view.handleWheel(event));
    return view;
  }

  /** 应用开启鼠标跟踪时把滚轮转成鼠标上报；返回 true 表示已接管。 */
  handleWheel(event: Pick<WheelEvent, "deltaY" | "clientX" | "clientY">): boolean {
    const wasm = this.terminal.wasmTerm;
    const canvas = this.terminal.renderer?.getCanvas();
    const metrics = this.terminal.renderer?.getMetrics();
    if (!wasm || !canvas || !metrics || metrics.width === 0 || metrics.height === 0) return false;
    const rect = canvas.getBoundingClientRect();
    const col = Math.min(this.cols - 1, Math.floor((event.clientX - rect.left) / metrics.width));
    const row = Math.min(this.rows - 1, Math.floor((event.clientY - rect.top) / metrics.height));
    const report = encodeWheelReport(event.deltaY, col, row, (mode) => wasm.getMode(mode, false));
    if (!report) return false;
    this.terminal.input(report, true);
    return true;
  }

  get cols(): number {
    return this.terminal.cols;
  }

  get rows(): number {
    return this.terminal.rows;
  }

  /** cell 级网格（活动屏幕 + 回滚）；open 之后才可用。 */
  get grid(): GridSource | null {
    return (this.terminal.wasmTerm as unknown as GridSource | undefined) ?? null;
  }

  /** CPR 等应答用的光标位置（视口相对，0 起）。 */
  get cursor(): { x: number; y: number } {
    const active = this.terminal.buffer.active;
    return { x: active.cursorX, y: active.cursorY };
  }

  write(data: TerminalWriteData, callback?: () => void): void {
    if (this.disposed) return;
    let wrote = false;
    feedThroughHooks(this.hooks, this.decoder, data, (chunk) => {
      wrote = true;
      this.terminal.write(chunk, callback);
    });
    if (!wrote && callback) callback();
  }

  onData(listener: (data: string) => void): HookDisposable {
    return this.terminal.onData(listener);
  }

  onResize(listener: (size: { cols: number; rows: number }) => void): HookDisposable {
    return this.terminal.onResize(listener);
  }

  onTitleChange(listener: (title: string) => void): HookDisposable {
    return this.terminal.onTitleChange(listener);
  }

  onBell(listener: () => void): HookDisposable {
    return this.terminal.onBell(listener);
  }

  resize(cols: number, rows: number): void {
    if (this.disposed) return;
    this.terminal.resize(cols, rows);
  }

  /** 按容器尺寸自适应行列；返回新尺寸（容器不可见时返回 null）。 */
  fit(): { cols: number; rows: number } | null {
    if (this.disposed) return null;
    const proposed = this.fitAddon.proposeDimensions();
    if (!proposed) return null;
    this.resize(proposed.cols, proposed.rows);
    return proposed;
  }

  focus(): void {
    this.terminal.focus();
  }

  blur(): void {
    this.terminal.blur();
  }

  getSelection(): string {
    return this.terminal.getSelection();
  }

  hasSelection(): boolean {
    return this.terminal.hasSelection();
  }

  clearSelection(): void {
    this.terminal.clearSelection();
  }

  selectAll(): void {
    this.terminal.selectAll();
  }

  scrollToBottom(): void {
    this.terminal.scrollToBottom();
  }

  scrollLines(amount: number): void {
    this.terminal.scrollLines(amount);
  }

  /**
   * 终端 reset：RIS + 清回滚，并清钩子流状态（处理器保留）。
   * 不调 ghostty-web 的 terminal.reset()：它在同一 WASM 实例里 free + 新建终端，
   * 会踩到「释放内存不清零」的残留问题（见 GhosttyRuntime.createGhostty）。
   */
  reset(): void {
    this.hooks.reset();
    this.terminal.write("\x1bc\x1b[3J");
  }

  snapshot(scrollbackLimit?: number): GridTextSnapshot | null {
    const grid = this.grid;
    return grid ? snapshotGrid(grid, scrollbackLimit) : null;
  }

  /** 全量 ANSI 快照（SerializeAddon 的替代）；open 之前返回空串。 */
  serialize(scrollbackLimit?: number): string {
    const wasm = this.terminal.wasmTerm;
    if (!wasm) return "";
    wasm.update(); // getColors() 读的是 render state，需先同步
    return serializeGridToAnsi(wasm as unknown as GridSource, {
      scrollbackLimit,
      defaults: defaultsFromColors(wasm.getColors()),
    });
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.terminal.dispose();
  }
}
