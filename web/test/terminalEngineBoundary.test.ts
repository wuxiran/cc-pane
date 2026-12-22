// 终端引擎收口守卫：@xterm/* 只能出现在 xterm 引擎实现目录里。
//
// 背景：终端模拟器收口到 TerminalEngine 接口（components/panes/terminal/engine/types.ts），
// 后续要并存第二、第三个引擎（libghostty-vt WASM + Canvas、daemon 侧屏幕模型 + 自研渲染器）。
// 应用层一旦直接 import @xterm，就会长出只有 xterm 才能满足的依赖，第二个引擎就接不进来。
// 需要新能力时扩 TerminalEngine 接口（并在 capabilities 里声明），不要绕过它。
//
// 允许：engine/xterm/ 目录（含 WebGL 诊断台）、vendored serializer、测试文件。
import { describe, expect, it } from "vitest";

const RAW_MODULES = import.meta.glob("../**/*.{ts,tsx}", {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;

const ALLOWED_PREFIXES = [
  // xterm 引擎实现（XtermEngine / 运行时懒加载 / 渲染器控制器 / addon 封装 / 私有 API）
  "components/panes/terminal/engine/xterm/",
  // vendored @xterm/addon-serialize（只被 xtermRuntime 动态装载）
  "lib/vendor/xterm-serialize/",
];

/** 静态 / 动态 / 类型位置的 @xterm 模块引用（`from "@xterm/…"`、`import("@xterm/…")`、`import "@xterm/…"`）。 */
const XTERM_SPECIFIER = /(?:from\s+|import\s*\(\s*|import\s+)["']@xterm\//;

function relativePath(key: string): string {
  return key.replace(/^\.\.\//, "");
}

function stripComments(source: string): string {
  return source.replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");
}

function isScanned(path: string): boolean {
  if (/\.test\.tsx?$/.test(path)) return false;
  if (path.startsWith("test/")) return false;
  return !ALLOWED_PREFIXES.some((prefix) => path.startsWith(prefix));
}

describe("terminal engine boundary", () => {
  const entries = Object.entries(RAW_MODULES).map(([key, source]) => [relativePath(key), source] as const);

  it("扫描到前端源码与 xterm 引擎实现", () => {
    expect(entries.length).toBeGreaterThan(0);
    expect(entries.some(([path]) => path === "components/panes/terminal/engine/xterm/XtermEngine.ts")).toBe(true);
  });

  it("只有 engine/xterm/ 与 vendored serializer 可以引用 @xterm/*", () => {
    const violations = entries
      .filter(([path]) => isScanned(path))
      .filter(([, source]) => XTERM_SPECIFIER.test(stripComments(source)))
      .map(([path]) => path);
    expect(
      violations,
      `这些文件直接引用了 @xterm/*：\n${violations.join("\n")}\n` +
        "请改为依赖 components/panes/terminal/engine/types.ts 的 TerminalEngine 接口；" +
        "确属 xterm 实现细节的代码应放进 components/panes/terminal/engine/xterm/。",
    ).toEqual([]);
  });

  it("守卫本身能识别三种引用写法", () => {
    expect(XTERM_SPECIFIER.test('import type { Terminal } from "@xterm/xterm";')).toBe(true);
    expect(XTERM_SPECIFIER.test('const m = import("@xterm/addon-fit");')).toBe(true);
    expect(XTERM_SPECIFIER.test('import "@xterm/xterm/css/xterm.css";')).toBe(true);
    expect(XTERM_SPECIFIER.test(stripComments('// import x from "@xterm/xterm"'))).toBe(false);
  });
});
