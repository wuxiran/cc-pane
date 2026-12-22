/**
 * 重依赖懒加载边界守护。
 *
 * monaco-editor / @monaco-editor/react 一旦在入口静态图出现，构建产物里 ~950kB(gzip)
 * 的 monaco chunk 就会被 index.html modulepreload，首屏强制下载。这里用源码扫描
 * 钉住边界，防止后续改动把静态 import 加回来（bundle 预算脚本守产物，本测试守源码）。
 */
import { describe, expect, it } from "vitest";

// @ts-expect-error 测试运行在 Node；前端 tsconfig 刻意不引入 @types/node。
import { readFileSync } from "node:fs";

function readWebFile(relativePath: string): string {
  // 与 colorGuard.test.ts 一致：vitest 从仓库根启动，直接读 cwd 相对路径。
  return readFileSync(`web/${relativePath}`, "utf8");
}

/** 静态值导入（`import type` 会被擦除，不构成运行时依赖，允许存在）。 */
function staticValueImports(source: string, specifier: string): string[] {
  return source
    .split("\n")
    .filter((line) => {
      if (!line.includes(`from "${specifier}"`) && !line.includes(`import "${specifier}"`)) return false;
      return !/^\s*import\s+type\b/.test(line) && !/^\s*\/\//.test(line);
    });
}

describe("heavy dependency lazy boundaries", () => {
  it("main.tsx does not statically import monaco", () => {
    const main = readWebFile("main.tsx");
    expect(staticValueImports(main, "monaco-editor")).toEqual([]);
    expect(staticValueImports(main, "@monaco-editor/react")).toEqual([]);
  });

  it("EditorView loads monaco through the lazy boundary module", () => {
    const source = readWebFile("components/editor/EditorView.tsx");
    expect(staticValueImports(source, "@monaco-editor/react")).toEqual([]);
    expect(staticValueImports(source, "monaco-editor")).toEqual([]);
    expect(source).toContain('lazyWithRetry');
    expect(source).toContain('import("./MonacoCodeEditor")');
    expect(source).toContain("<Suspense");
  });

  it("the monaco boundary module owns loader.config", () => {
    const boundary = readWebFile("components/editor/MonacoCodeEditor.tsx");
    expect(boundary).toContain("loader.config({ monaco })");
  });

  it("codemirror stays behind the JsonEditor lazy boundary", () => {
    const panel = readWebFile("components/providers/ProviderFormPanel.tsx");
    expect(panel).toContain('import("@/components/editor/JsonEditor")');
    expect(staticValueImports(panel, "codemirror")).toEqual([]);
    expect(staticValueImports(panel, "@codemirror/state")).toEqual([]);
  });

  it("recharts stays behind the HomeUsageStats lazy boundary", () => {
    // 详细使用统计在状态栏「更多」打开的 UsageStatsDialog 里（已移出设置），
    // 懒加载边界落在弹窗对 HomeUsageStats 的动态 import 上；全局挂载点 AppDialogs 静态引入弹窗外壳。
    const dialog = readWebFile("components/statusbar/UsageStatsDialog.tsx");
    expect(dialog).toContain('import("@/components/home/HomeUsageStats")');
    expect(staticValueImports(dialog, "@/components/home/HomeUsageStats")).toEqual([]);
    expect(staticValueImports(dialog, "recharts")).toEqual([]);
    const settings = readWebFile("components/settings/SettingsPaneContent.tsx");
    expect(settings).not.toContain("HomeUsageStats");
    expect(staticValueImports(settings, "recharts")).toEqual([]);
  });

  it("mermaid is only dynamically imported", () => {
    const block = readWebFile("components/editor/MermaidBlock.tsx");
    expect(block).toContain('import("mermaid")');
    expect(staticValueImports(block, "mermaid")).toEqual([]);
  });

  it("xterm runtime loads only through the terminal dynamic-import boundary", () => {
    const boundary = readWebFile("components/panes/terminal/engine/xterm/xtermRuntime.ts");
    expect(boundary).toContain('import("@xterm/xterm")');
    expect(boundary).toContain('import("@xterm/addon-fit")');
    expect(boundary).toContain('import("@/lib/vendor/xterm-serialize/SerializeAddon")');
    expect(boundary).toContain('import("@xterm/addon-unicode11")');
    // 渲染器控制器静态值引用 @xterm/addon-webgl，必须随边界一起动态装载。
    expect(boundary).toContain('import("./terminalRendererController")');
  });

  it("terminal image addon stays behind its own gated lazy boundary", () => {
    // F7.4：addon-image 是 beta、默认关闭、独立懒加载，不并入 xtermRuntime。
    const boundary = readWebFile("components/panes/terminal/engine/xterm/terminalImageAddon.ts");
    expect(boundary).toContain('import("@xterm/addon-image")');
    // 唯一运行时取值入口：引擎只经本地 attach 封装附着；终端 init 只走引擎接口（按设置门控）。
    const engine = readWebFile("components/panes/terminal/engine/xterm/XtermEngine.ts");
    expect(engine).toContain('attachTerminalImageAddon');
    expect(staticValueImports(engine, "@xterm/addon-image")).toEqual([]);
    const init = readWebFile("components/panes/terminal/useTerminalInstanceInit.ts");
    expect(init).toContain('inlineImagesEnabled');
    expect(init).toContain('attachInlineImages');
    expect(staticValueImports(init, "@xterm/addon-image")).toEqual([]);
  });

  it("keeps @xterm/addon-image out of the shared xterm chunk so the gate holds", () => {
    // 源码级懒边界还不够：vite manualChunks 会把 node_modules/@xterm/* 一律卷进
    // "xterm" chunk。若不先把 addon-image 拆出来，它会被静态并入每次终端打开都加载的
    // xterm chunk，使「默认关闭」形同虚设。这里钉住两条规则：
    //   1) addon-image 专属规则存在且返回独立 chunk 名；
    //   2) 它排在通配 @xterm 规则之前（否则被前者先命中，专属规则永不生效）。
    const config = readFileSync("vite.config.ts", "utf8");
    const dedicatedLine = config
      .split("\n")
      .find((line: string) => line.includes("node_modules/@xterm/addon-image") && line.includes("return"));
    const wildcardLine = config
      .split("\n")
      .find((line: string) =>
        line.includes('node_modules/@xterm/') &&
        !line.includes("addon-image") &&
        line.includes("return"),
      );

    expect(dedicatedLine).toBeTruthy();
    expect(dedicatedLine).toContain("terminal-image-addon");
    expect(wildcardLine).toBeTruthy();
    expect(wildcardLine).toContain('"xterm"');
    expect(config.indexOf(dedicatedLine!)).toBeLessThan(config.indexOf(wildcardLine!));
  });

  it("terminal view files have no static @xterm value imports", () => {
    const xtermSpecifiers = [
      "@xterm/xterm",
      "@xterm/addon-fit",
      "@/lib/vendor/xterm-serialize/SerializeAddon",
      "@xterm/addon-unicode11",
      "@xterm/addon-webgl",
      "@xterm/addon-image",
      "@xterm/xterm/css/xterm.css",
    ];
    for (const file of [
      "components/panes/TerminalView.tsx",
      "components/panes/terminal/useTerminalInstanceInit.ts",
      "components/panes/terminal/engine/index.ts",
      "components/panes/terminal/engine/xterm/xtermRuntime.ts",
      "components/panes/terminal/engine/xterm/XtermEngine.ts",
    ]) {
      const source = readWebFile(file);
      for (const specifier of xtermSpecifiers) {
        expect(staticValueImports(source, specifier)).toEqual([]);
      }
    }
  });

  it("the webgl renderer controller is only dynamically reachable from the terminal view", () => {
    const init = readWebFile("components/panes/terminal/useTerminalInstanceInit.ts");
    expect(staticValueImports(init, "./engine/xterm/terminalRendererController")).toEqual([]);
    const view = readWebFile("components/panes/TerminalView.tsx");
    expect(staticValueImports(view, "./terminal/engine/xterm/terminalRendererController")).toEqual([]);
    const engine = readWebFile("components/panes/terminal/engine/xterm/XtermEngine.ts");
    expect(staticValueImports(engine, "./terminalRendererController")).toEqual([]);
  });
});
