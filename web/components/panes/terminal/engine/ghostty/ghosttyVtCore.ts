// 无头 libghostty-vt 内核：VT 解析 + 屏幕模型 + 序列钩子，不碰 DOM。
//
// 用途：单测（Node 下直接跑真 WASM）、基准、未来「daemon 屏幕模型 + 自研渲染器」
// 引擎的前端对照实现。带渲染的引擎（ghosttyView.ts）与它共用 feedThroughHooks。
import type { Ghostty, GhosttyTerminal } from "ghostty-web";
import type { GhosttyRuntime } from "./ghosttyRuntime";
import { snapshotGrid, readViewportLines, type GridSource, type GridTextSnapshot } from "./ghosttyGrid";
import { defaultsFromColors, serializeGridToAnsi } from "./ghosttyAnsiSnapshot";
import { VtSequenceHooks } from "./vtSequenceHooks";
import { scrollbackLinesToBytes } from "./ghosttyScrollback";

export type TerminalWriteData = string | Uint8Array;

/**
 * 把一段输出经钩子过滤后交给仿真器。没有注册任何钩子时字节直通（零解码）；
 * 有钩子时按 UTF-8 流式解码（跨 chunk 的半个多字节字符由 decoder 暂存）。
 */
export function feedThroughHooks(
  hooks: VtSequenceHooks,
  decoder: TextDecoder,
  data: TerminalWriteData,
  sink: (data: TerminalWriteData) => void,
): void {
  if (!hooks.hasHandlers && hooks.pendingLength === 0) {
    sink(data);
    return;
  }
  const text = typeof data === "string" ? data : decoder.decode(data, { stream: true });
  // 处理器触发前先把前面的文本写进仿真器（CPR 等要读到最新光标），剩余尾巴最后写。
  const rest = hooks.process(text, (head) => sink(head));
  if (rest.length > 0) sink(rest);
}

export interface GhosttyVtCoreOptions {
  cols: number;
  rows: number;
  /** 回滚行数（xterm 口径），内部换算成字节上限。 */
  scrollback?: number;
}

export class GhosttyVtCore {
  readonly hooks = new VtSequenceHooks();
  readonly terminal: GhosttyTerminal;
  private readonly decoder = new TextDecoder();
  private disposed = false;

  /** 每个内核独占一个 WASM 实例（原因见 GhosttyRuntime.createGhostty）。 */
  static async create(runtime: GhosttyRuntime, options: GhosttyVtCoreOptions): Promise<GhosttyVtCore> {
    return new GhosttyVtCore(await runtime.createGhostty(), options);
  }

  constructor(ghostty: Ghostty, options: GhosttyVtCoreOptions) {
    this.terminal = ghostty.createTerminal(options.cols, options.rows, {
      scrollbackLimit: scrollbackLinesToBytes(options.scrollback ?? 10_000, options.cols),
    });
  }

  get cols(): number {
    return this.terminal.cols;
  }

  get rows(): number {
    return this.terminal.rows;
  }

  get grid(): GridSource {
    return this.terminal as unknown as GridSource;
  }

  write(data: TerminalWriteData): void {
    if (this.disposed) return;
    feedThroughHooks(this.hooks, this.decoder, data, (chunk) => this.terminal.write(chunk));
  }

  resize(cols: number, rows: number): void {
    if (this.disposed || (cols === this.cols && rows === this.rows)) return;
    this.terminal.resize(cols, rows);
  }

  /** 仿真器自己产生的应答（未被钩子接管的 DSR 等），调用方负责写回 PTY。 */
  drainResponses(): string[] {
    const responses: string[] = [];
    for (let response = this.terminal.readResponse(); response; response = this.terminal.readResponse()) {
      responses.push(response);
    }
    return responses;
  }

  cursor(): { x: number; y: number } {
    const cursor = this.terminal.getCursor();
    return { x: cursor.x, y: cursor.y };
  }

  viewportText(): string[] {
    return readViewportLines(this.grid);
  }

  snapshot(scrollbackLimit?: number): GridTextSnapshot {
    return snapshotGrid(this.grid, scrollbackLimit);
  }

  /** 全量 ANSI 快照（写回任意终端即可还原画面）。 */
  serialize(scrollbackLimit?: number): string {
    this.terminal.update(); // getColors() 读的是 render state，需先同步
    return serializeGridToAnsi(this.grid, {
      scrollbackLimit,
      defaults: defaultsFromColors(this.terminal.getColors()),
    });
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.terminal.free();
  }
}
