/**
 * ghostty-web 懒加载边界守护：ghostty-web 本体 + WASM 只能经 ghosttyRuntime.ts 的
 * 动态 import 取回，其余源码一律 `import type`。这样默认 xterm 路径的首屏 / 终端
 * chunk 都不会被 ghostty 拖大（bundle 预算脚本守产物，本测试守源码）。
 */
import { describe, expect, it } from "vitest";

const SOURCES = import.meta.glob("../../../../../**/*.{ts,tsx}", {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;

function valueImportsOfGhosttyWeb(source: string): string[] {
  return source.split("\n").filter((line) => {
    if (!/from "ghostty-web(\/[^"]*)?"|import "ghostty-web/.test(line)) return false;
    return !/^\s*import\s+type\b/.test(line) && !/^\s*\/\//.test(line);
  });
}

describe("ghostty-web lazy boundary", () => {
  it("scans the web sources", () => {
    expect(Object.keys(SOURCES).length).toBeGreaterThan(100);
  });

  it("no file statically imports ghostty-web values", () => {
    const offenders = Object.entries(SOURCES)
      .filter(([path]) => !/\.test\./.test(path))
      .flatMap(([path, source]) => valueImportsOfGhosttyWeb(source).map((line) => `${path}: ${line.trim()}`));
    expect(offenders).toEqual([]);
  });

  it("the runtime module owns the dynamic imports", () => {
    const runtime = Object.entries(SOURCES).find(([path]) => /(^|\/)ghosttyRuntime\.ts$/.test(path));
    expect(runtime?.[1]).toContain('import("ghostty-web")');
    expect(runtime?.[1]).toContain('import("ghostty-web/ghostty-vt.wasm?url")');
  });

  it("only the runtime module dynamically imports ghostty-web", () => {
    const importers = Object.entries(SOURCES)
      .filter(([path]) => !/\.test\./.test(path))
      .filter(([, source]) => source.includes('import("ghostty-web'))
      .map(([path]) => path);
    // 同目录文件的 glob key 被规范成 "./x.ts"。
    expect(importers).toEqual(["./ghosttyRuntime.ts"]);
  });
});
