// GhosttyEngine 的小零件：事件发射器、运行期选项映射、无 GPU 的渲染器控制器。
import type { ITheme, Terminal } from "ghostty-web";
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
 *   - fontSize / fontFamily / cursorStyle / cursorBlink / disableStdin：转给 ghostty-web 的
 *     options 代理（它自己会重测量字体 / 改光标）；
 *   - theme：额外调 renderer.setTheme。已知限制：ANSI 调色板与默认前景 / 背景在构造期
 *     写进 WASM，已输出的内容颜色不会跟着变（新建终端才完全生效）；
 *   - scrollback / allowTransparency：libghostty-vt 不支持运行期修改，只记账。
 */
export function createGhosttyEngineOptions(term: Terminal): TerminalEngineOptions {
  const local: TerminalEngineOptions = {};
  const forwarded = new Set<OptionKey>(["fontSize", "fontFamily", "cursorStyle", "cursorBlink", "disableStdin"]);
  return new Proxy(local, {
    get(target, key: string) {
      if (forwarded.has(key as OptionKey)) return (term.options as Record<string, unknown>)[key];
      if (key === "theme") return target.theme ?? term.options.theme;
      return (target as Record<string, unknown>)[key];
    },
    set(target, key: string, value: unknown) {
      if (forwarded.has(key as OptionKey)) {
        (term.options as Record<string, unknown>)[key] = value;
        return true;
      }
      if (key === "theme") {
        target.theme = value as TerminalEngineOptions["theme"];
        term.renderer?.setTheme(value as ITheme);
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
