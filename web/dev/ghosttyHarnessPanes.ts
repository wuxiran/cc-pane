// 对照台的终端封装：xterm 与 ghostty 都经引擎工厂（engine/index.ts）创建，统一成
// HarnessPane，供回放 / 文本对比 / 基准使用。文本经 TerminalEngine.buffer 读取——
// 两边走同一个接口，顺带验证 ghostty 的 buffer 适配。仅 dev 对照台引用。
import { loadTerminalEngineFactory, type TerminalEngine, type TerminalEngineKind } from "@/components/panes/terminal/engine";
import { DARK_TERMINAL_THEME } from "@/components/panes/terminalTheme";
import { MINIMUM_TERMINAL_CONTRAST_RATIO } from "@/components/panes/terminalContrast";

export type XtermRendererChoice = "webgl" | "dom";

export interface HarnessPane {
  name: string;
  engine: TerminalEngine;
  write: (data: string, callback?: () => void) => void;
  /** 写完整段并等待解析完成。 */
  writeAll: (data: string) => Promise<void>;
  resize: (cols: number, rows: number) => void;
  /** 整个缓冲（回滚 + 屏幕）的物理行文本（行尾去空格、去尾部空行）。 */
  text: () => string;
  extraMemoryBytes?: () => number;
  dispose: () => void;
}

const FONT_FAMILY = '"Maple Mono NF CN", "SF Mono", Menlo, "PingFang SC", monospace';
const FONT_SIZE = 13;

export interface CreatePaneOptions {
  kind: TerminalEngineKind;
  cols: number;
  rows: number;
  renderer?: XtermRendererChoice;
  /** 注册应用实际使用的 CSI / OSC 钩子（全部返回 false，只测拦截开销）。 */
  withAppHooks?: boolean;
}

function bufferText(engine: TerminalEngine): string {
  const buffer = engine.buffer.active;
  const lines: string[] = [];
  for (let i = 0; i < buffer.length; i++) lines.push(buffer.getLine(i)?.translateToString(true) ?? "");
  while (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
  return lines.join("\n");
}

function registerAppLikeHooks(engine: TerminalEngine): void {
  const pass = () => false;
  for (const id of [
    { final: "n" },
    { prefix: "?", final: "n" },
    { final: "c" },
    { prefix: "?", final: "u" },
    { prefix: ">", final: "u" },
    { prefix: "<", final: "u" },
  ]) {
    engine.onCsi(id, pass);
  }
  for (const ident of [4, 10, 11]) engine.onOsc(ident, pass);
}

interface WasmMemoryOwner {
  raw?: { wasmTerm?: { memory?: WebAssembly.Memory } };
}

export async function createEnginePane(host: HTMLElement, options: CreatePaneOptions): Promise<HarnessPane> {
  const factory = await loadTerminalEngineFactory(options.kind);
  const engine = factory.create({
    fontSize: FONT_SIZE,
    fontFamily: FONT_FAMILY,
    cursorStyle: "block",
    cursorBlink: false,
    scrollback: 10_000,
    theme: DARK_TERMINAL_THEME,
    minimumContrastRatio: MINIMUM_TERMINAL_CONTRAST_RATIO,
  });
  engine.open(host);
  engine.resize(options.cols, options.rows);
  engine.enableUnicode11();
  const controller = engine.createRendererController({ logger: () => {}, onRendererChanged: () => {} });
  controller.configure(options.renderer ?? "webgl");
  if (options.withAppHooks) registerAppLikeHooks(engine);
  const write: HarnessPane["write"] = (data, callback) => engine.write(data, callback);
  const suffix = options.kind === "xterm" ? `-${options.renderer ?? "webgl"}` : options.withAppHooks ? "+hooks" : "";
  return {
    name: `${options.kind}${suffix}`,
    engine,
    write,
    writeAll: (data) => new Promise((resolve) => write(data, resolve)),
    resize: (cols, rows) => engine.resize(cols, rows),
    text: () => bufferText(engine),
    extraMemoryBytes:
      options.kind === "ghostty"
        ? () => (engine as unknown as WasmMemoryOwner).raw?.wasmTerm?.memory?.buffer.byteLength ?? 0
        : undefined,
    dispose: () => {
      controller.dispose();
      engine.dispose();
    },
  };
}
