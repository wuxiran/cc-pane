// GhosttyEngine 的小零件：事件发射器、运行期选项映射、无 GPU 的渲染器控制器。
import type { Terminal } from "ghostty-web";
import type {
  TerminalDisposable,
  TerminalEngineOptions,
  TerminalRendererController,
  TerminalRendererControllerOptions,
  TerminalRendererDiagnostics,
} from "../types";

export class Emitter<T> {
  private listeners = new Set<(event: T) => void>();

  on(listener: (event: T) => void): TerminalDisposable {
    this.listeners.add(listener);
    return { dispose: () => void this.listeners.delete(listener) };
  }

  fire(event: T): void {
    for (const listener of [...this.listeners]) {
      try {
        listener(event);
      } catch (error) {
        console.warn("[GhosttyEngine] listener threw:", error);
      }
    }
  }

  clear(): void {
    this.listeners.clear();
  }
}

type OptionKey = keyof TerminalEngineOptions;

/**
 * 运行期选项：逐键赋值即生效（TerminalEngine 契约）。
 *   - 其余各项转给 ghostty-web 的 options 代理，立即生效（含主题与回滚行数）；
 *   - allowTransparency：构造期选项，只记账。
 */
export function createGhosttyEngineOptions(term: Terminal): TerminalEngineOptions {
  const local: TerminalEngineOptions = {};
  const forwarded = new Set<OptionKey>([
    "fontSize", "fontFamily", "cursorStyle", "cursorBlink", "disableStdin", "theme", "scrollback",
  ]);
  return new Proxy(local, {
    get(target, key: string) {
      if (forwarded.has(key as OptionKey)) return (term.options as Record<string, unknown>)[key];
      return (target as Record<string, unknown>)[key];
    },
    set(target, key: string, value: unknown) {
      if (forwarded.has(key as OptionKey)) {
        (term.options as Record<string, unknown>)[key] = value;
        return true;
      }
      (target as Record<string, unknown>)[key] = value;
      return true;
    },
  });
}

/** 只有 Canvas2D 一种渲染器：configure / WebGL 相关操作都是 no-op，repaint 强制整屏重绘。 */
export function createGhosttyRendererController(
  repaint: () => void,
  options: TerminalRendererControllerOptions,
): TerminalRendererController {
  let requestedMode: TerminalRendererDiagnostics["requestedMode"] = "auto";
  const diagnostics = (): TerminalRendererDiagnostics => ({
    activeRenderer: "dom",
    requestedMode,
    decisionReason: "ghostty-canvas2d",
    contextLossCount: 0,
    atlasClearCount: 0,
    atlasChangeCount: 0,
    atlasCanvasCount: 0,
    atlasRefreshDeferredCount: 0,
    webglRecreateCount: 0,
    lastError: null,
    lastDevicePixelRatio: typeof window === "undefined" ? 1 : window.devicePixelRatio,
    webglRenderer: null,
    webglVendor: null,
    webglDisabledAfterContextLoss: false,
  });
  const repaintFor = (reason: string) => {
    options.logger("ghostty.repaint", { reason });
    repaint();
    return true;
  };
  return {
    configure: (mode) => {
      requestedMode = mode;
    },
    dispose: () => {},
    repaint: (reason) => void repaintFor(reason),
    refreshDisplay: repaintFor,
    clearTextureAtlas: () => false,
    recreateWebgl: () => false,
    suspendWebgl: () => {},
    resumeWebgl: () => {},
    getDiagnostics: diagnostics,
    getActiveRenderer: () => "dom",
  };
}
