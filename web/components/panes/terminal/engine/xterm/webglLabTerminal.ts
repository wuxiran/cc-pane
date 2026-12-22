// WebGL 花屏复现台（components/dev/WebglReproLab.tsx）专用的裸 xterm 构造。
//
// 逃生口：诊断台要复现的正是 xterm WebGL 图集问题，必须绕过 TerminalEngine 的生产
// 选项与自愈链路，直接驱动 xterm + 生产 TerminalRendererController。xterm 细节收在这里，
// 诊断台本身不 import @xterm/*。只被 ?mode=webgl-lab 懒加载，不进生产终端路径。
import { Terminal } from "@xterm/xterm";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import "@xterm/xterm/css/xterm.css";
import { createTerminalRendererController } from "./terminalRendererController";
import type { TerminalRendererController } from "../types";

export interface WebglLabTerminalHandle {
  term: Pick<Terminal, "write" | "dispose">;
  controller: TerminalRendererController;
  hostEl: HTMLDivElement;
}

function noopLogger() {
  /* 诊断台不需要把渲染器日志外发 */
}

export function makeWebglLabTerminal(
  host: HTMLDivElement,
  font: string,
  fontSize: number,
  cols: number,
  rows: number,
  theme: { background: string; foreground: string },
): WebglLabTerminalHandle {
  const term = new Terminal({
    cols,
    rows,
    fontFamily: font,
    fontSize,
    allowProposedApi: true,
    scrollback: 2000,
    theme,
  });
  const unicode11 = new Unicode11Addon();
  term.loadAddon(unicode11);
  term.unicode.activeVersion = "11";
  term.open(host);
  const controller = createTerminalRendererController({
    term,
    logger: noopLogger,
    onRendererChanged: () => {},
  });
  return { term, controller, hostEl: host };
}
