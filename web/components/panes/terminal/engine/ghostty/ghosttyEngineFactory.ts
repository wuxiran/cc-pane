// ghostty 引擎工厂：取回运行时 + 自检一次（能实例化 WASM、能建终端），失败即 reject，
// 由调用方回退到 xterm。经 engine/index.ts 的动态 import 到达，本模块与 ghostty-web
// 都不进 xterm 路径的 chunk。
import type { TerminalEngine, TerminalEngineCapabilities, TerminalEngineCreateOptions } from "../types";
import { GHOSTTY_ENGINE_CAPABILITIES } from "./ghosttyCapabilities";
import { loadGhosttyRuntime, type GhosttyRuntime, type LoadGhosttyRuntimeOptions } from "./ghosttyRuntime";
import { GhosttyEngine } from "./GhosttyEngine";

export interface GhosttyEngineFactory {
  readonly kind: "ghostty";
  readonly capabilities: Readonly<TerminalEngineCapabilities>;
  readonly runtime: GhosttyRuntime;
  create(options: TerminalEngineCreateOptions): TerminalEngine;
}

/** 建一个 4x2 终端写一个字再释放：WASM 能跑、C API 形状对得上才算可用。 */
export function selfTestGhosttyRuntime(runtime: GhosttyRuntime): void {
  const terminal = runtime.createGhosttySync().createTerminal(4, 2);
  try {
    terminal.write("ok");
    if (terminal.getCursor().x !== 2) throw new Error("[ghostty] self-test: unexpected cursor position");
  } finally {
    terminal.free();
  }
}

let factoryPromise: Promise<GhosttyEngineFactory> | null = null;

export function loadGhosttyEngineFactory(options: LoadGhosttyRuntimeOptions = {}): Promise<GhosttyEngineFactory> {
  const build = async (): Promise<GhosttyEngineFactory> => {
    const runtime = await loadGhosttyRuntime(options);
    selfTestGhosttyRuntime(runtime);
    return {
      kind: "ghostty",
      capabilities: GHOSTTY_ENGINE_CAPABILITIES,
      runtime,
      create: (createOptions) => new GhosttyEngine(runtime, createOptions),
    };
  };
  if (options.wasmBinary) return build();
  if (!factoryPromise) {
    factoryPromise = build();
    factoryPromise.catch(() => {
      factoryPromise = null;
    });
  }
  return factoryPromise;
}
