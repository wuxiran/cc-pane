// @ts-expect-error -- 前端 tsconfig 不带 node 类型；index.css 走 Tailwind 管线，?raw 导入拿到空串。
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import view from "../components/panes/TerminalView.tsx?raw";

// 全局 border-box 下，host 自带 padding 会被 FitAddon 当成可用高度，多算一行、末行被裁。
// jsdom 不做布局，测不出裁切，只能守住「padding 在外层、不在 host」这条结构约定。
const cssSource: string = readFileSync("web/assets/index.css", "utf8");
const css = cssSource.replace(/\/\*[\s\S]*?\*\//g, "");

function rulesFor(selector: string): string {
  return [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)]
    .filter(([, selectors]) => selectors.split(",").some((s) => s.trim() === selector))
    .map(([, , body]) => body)
    .join("\n");
}

describe("terminal gutter", () => {
  it("keeps the padding on the wrapper, never on the measured host", () => {
    expect(rulesFor(".cc-terminal-gutter")).toMatch(/padding:/);
    expect(rulesFor(".cc-terminal-host")).not.toMatch(/padding/);
  });

  it("wraps the terminal host in the gutter", () => {
    expect(view).toMatch(/className="cc-terminal-gutter [^"]*">[\s\S]*?className="cc-terminal-host (?![^"]*\bp[xytrbl]?-)/);
  });
});
