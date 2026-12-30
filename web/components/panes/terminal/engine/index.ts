// 终端引擎注册表 / 工厂。应用层唯一的引擎取值入口。
//
// "xterm"（默认）与 "ghostty"（实验，设置「终端引擎」切换，只影响新建终端）；后续引擎（libghostty-vt WASM + Canvas、daemon 侧屏幕模型 + 自研
// 渲染器）在这里登记 loader 即可，调用方不变。引擎模块各自负责懒加载自己的重依赖，
// 这里不静态引用任何引擎的运行时值以外的东西（xtermRuntime 本身只动态 import @xterm）。
import type {
  TerminalEngine,
  TerminalEngineCapabilities,
  TerminalEngineCreateOptions,
  TerminalEngineKind,
} from "./types";
import { GHOSTTY_ENGINE_ENABLED } from "./engineAvailability";
import { loadXtermRuntime } from "./xterm/xtermRuntime";

export type * from "./types";

/** 引擎工厂：加载完成后同步构造实例（init 依赖这一点保持挂载时序）。 */
export interface TerminalEngineFactory {
  readonly kind: TerminalEngineKind;
  readonly capabilities: Readonly<TerminalEngineCapabilities>;
  create(options: TerminalEngineCreateOptions): TerminalEngine;
}

const ENGINE_LOADERS: Record<TerminalEngineKind, () => Promise<TerminalEngineFactory>> = {
  xterm: loadXtermRuntime,
  // 双层懒加载：ghostty 引擎代码与 ghostty-web / WASM 都只在选中 ghostty 时取回。
  ghostty: () => import("./ghostty/ghosttyEngineFactory").then((m) => m.loadGhosttyEngineFactory()),
};

/** 默认引擎。设置 terminal.terminalEngine 缺省 / 未知值都落到这里。 */
export const DEFAULT_TERMINAL_ENGINE_KIND: TerminalEngineKind = "xterm";

/** 预取 / 取回引擎工厂（模块级缓存在各引擎 loader 内；失败不缓存）。 */
export function loadTerminalEngineFactory(
  kind: TerminalEngineKind = DEFAULT_TERMINAL_ENGINE_KIND,
): Promise<TerminalEngineFactory> {
  return ENGINE_LOADERS[kind]();
}

/** 便捷入口：取回工厂并构造一个实例。 */
export async function createTerminalEngine(
  kind: TerminalEngineKind,
  options: TerminalEngineCreateOptions,
): Promise<TerminalEngine> {
  const factory = await loadTerminalEngineFactory(kind);
  return factory.create(options);
}

export function isTerminalEngineKind(value: unknown): value is TerminalEngineKind {
  return value === "xterm" || value === "ghostty";
}

/**
 * 按设置取引擎工厂；非默认引擎加载 / 自检失败时回退到默认引擎并调用 onFallback
 * （调用方负责给用户可见提示），保证终端不会因为实验引擎坏掉而白屏。
 */
export async function loadPreferredTerminalEngineFactory(
  preferred: unknown,
  onFallback: (kind: TerminalEngineKind, error: unknown) => void,
): Promise<TerminalEngineFactory> {
  const requested = isTerminalEngineKind(preferred) ? preferred : DEFAULT_TERMINAL_ENGINE_KIND;
  const kind = requested === "ghostty" && !GHOSTTY_ENGINE_ENABLED ? DEFAULT_TERMINAL_ENGINE_KIND : requested;
  if (kind === DEFAULT_TERMINAL_ENGINE_KIND) return loadTerminalEngineFactory(kind);
  try {
    return await loadTerminalEngineFactory(kind);
  } catch (error) {
    onFallback(kind, error);
    return loadTerminalEngineFactory(DEFAULT_TERMINAL_ENGINE_KIND);
  }
}
