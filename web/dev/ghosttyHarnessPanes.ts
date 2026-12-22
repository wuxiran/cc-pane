// 对照台的两路终端封装：统一成 HarnessPane，供回放 / 文本对比 / 基准使用。
// 仅 dev 对照台引用（web/dev/ghostty-harness.html），不进生产入口。
import { loadXtermRuntime } from "@/components/panes/terminal/terminalXtermModules";
import { GhosttyView } from "@/components/panes/terminal/engine/ghostty/ghosttyView";
import { snapshotToText } from "@/components/panes/terminal/engine/ghostty/ghosttyGrid";

export type XtermRendererChoice = "webgl" | "dom";

export interface HarnessPane {
  name: string;
  write: (data: string, callback?: () => void) => void;
  /** 写完整段并等待解析完成。 */
  writeAll: (data: string) => Promise<void>;
  resize: (cols: number, rows: number) => void;
  /** 回滚 + 视口的物理行文本（行尾去空格、去尾部空行；ghostty 回滚区不暴露软换行标记，两边都按物理行比）。 */
  text: () => string;
  extraMemoryBytes?: () => number;
  dispose: () => void;
}

const FONT_FAMILY = '"Maple Mono NF CN", "SF Mono", Menlo, "PingFang SC", monospace';
const FONT_SIZE = 13;
const THEME = { background: "#0b0e14", foreground: "#d7dae0" };

function writeAllVia(write: HarnessPane["write"], data: string): Promise<void> {
  return new Promise((resolve) => write(data, resolve));
}

export async function createXtermPane(
  host: HTMLElement,
  cols: number,
  rows: number,
  renderer: XtermRendererChoice,
): Promise<HarnessPane> {
  const runtime = await loadXtermRuntime();
  const term = new runtime.Terminal({
    cols,
    rows,
    fontFamily: FONT_FAMILY,
    fontSize: FONT_SIZE,
    allowProposedApi: true,
    scrollback: 10_000,
    theme: THEME,
  });
  term.loadAddon(new runtime.Unicode11Addon());
  term.unicode.activeVersion = "11";
  term.open(host);
  const controller = runtime.createTerminalRendererController({
    term,
    logger: () => {},
    onRendererChanged: () => {},
  });
  controller.configure(renderer);
  const write: HarnessPane["write"] = (data, callback) => term.write(data, callback);
  return {
    name: `xterm-${renderer}`,
    write,
    writeAll: (data) => writeAllVia(write, data),
    resize: (c, r) => term.resize(c, r),
    text: () => {
      const buffer = term.buffer.active;
      const lines: string[] = [];
      for (let i = 0; i < buffer.length; i++) {
        const line = buffer.getLine(i);
        if (!line) continue;
        lines.push(line.translateToString(true));
      }
      while (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
      return lines.join("\n");
    },
    dispose: () => {
      controller.dispose();
      term.dispose();
    },
  };
}

interface WasmMemoryOwner {
  memory?: WebAssembly.Memory;
}

/** 应用实际注册的钩子集合（terminalParserHandlers.ts），全部返回 false：只测扫描开销。 */
function registerAppLikeHooks(view: GhosttyView): void {
  const pass = () => false;
  for (const id of [
    { final: "n" },
    { prefix: "?", final: "n" },
    { final: "c" },
    { prefix: "?", final: "u" },
    { prefix: ">", final: "u" },
    { prefix: "<", final: "u" },
  ]) {
    view.parser.registerCsiHandler(id, pass);
  }
  for (const ident of [4, 10, 11]) view.parser.registerOscHandler(ident, pass);
}

export async function createGhosttyPane(
  host: HTMLElement,
  cols: number,
  rows: number,
  withAppHooks = false,
): Promise<HarnessPane> {
  const view = await GhosttyView.create(host, {
    cols,
    rows,
    fontFamily: FONT_FAMILY,
    fontSize: FONT_SIZE,
    scrollback: 10_000,
    theme: THEME,
  });
  if (withAppHooks) registerAppLikeHooks(view);
  const write: HarnessPane["write"] = (data, callback) => view.write(data, callback);
  return {
    name: withAppHooks ? "ghostty+hooks" : "ghostty",
    write,
    writeAll: (data) => writeAllVia(write, data),
    resize: (c, r) => view.resize(c, r),
    text: () => {
      const snapshot = view.snapshot(10_000);
      return snapshot ? snapshotToText(snapshot) : "";
    },
    extraMemoryBytes: () => {
      const wasm = view.terminal.wasmTerm as unknown as WasmMemoryOwner | undefined;
      return wasm?.memory?.buffer.byteLength ?? 0;
    },
    dispose: () => view.dispose(),
  };
}
