// 终端引擎注册表 / 工厂。应用层唯一的引擎取值入口。
//
// 目前只有 "xterm"；后续引擎（libghostty-vt WASM + Canvas、daemon 侧屏幕模型 + 自研
// 渲染器）在这里登记 loader 即可，调用方不变。引擎模块各自负责懒加载自己的重依赖，
// 这里不静态引用任何引擎的运行时值以外的东西（xtermRuntime 本身只动态 import @xterm）。
import type {
  TerminalEngine,
  TerminalEngineCapabilities,
  TerminalEngineCreateOptions,
  TerminalEngineKind,
} from "./types";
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
};

/** 默认引擎。暂无设置入口；切换引擎的 UI 留到第二个引擎落地时再做。 */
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
