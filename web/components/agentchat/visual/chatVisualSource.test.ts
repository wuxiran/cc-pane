import { describe, expect, it } from "vitest";
import type { Element } from "hast";
import { fenceKind, isFenceClosed } from "./chatVisualSource";

function pre(source: string, start = 0, end = source.length): Element {
  const point = (offset: number) => ({ line: 1, column: 1, offset });
  return { type: "element", tagName: "pre", properties: {}, children: [], position: { start: point(start), end: point(end) } };
}

describe("fenceKind", () => {
  it("only the dedicated fences preview by themselves", () => {
    expect(fenceKind("html-preview")).toBe("auto");
    expect(fenceKind("svg-preview")).toBe("auto");
    expect(fenceKind("html")).toBe("manual");
    expect(fenceKind("SVG")).toBe("manual");
    expect(fenceKind("mermaid")).toBe("mermaid");
    expect(fenceKind("xml")).toBeNull();
    expect(fenceKind("")).toBeNull();
  });
});

describe("isFenceClosed", () => {
  it.each([
    ["```html\n<p>\n```", true],
    ["~~~html\n<p>\n~~~", true],
    ["```html\n<p>\n  > ```", true],
    ["```html\n<p>", false],
    ["```html", false],
    ["````html\n```\n", false],
    ["```html\n~~~", false],
    ["    <p>\n    </p>", false],
  ])("%j → %s", (source, expected) => {
    expect(isFenceClosed(pre(source), source, false)).toBe(expected);
  });

  it("waits for the newline after the closing fence while streaming", () => {
    const fence = "```html\n<p>\n```";
    expect(isFenceClosed(pre(fence), fence, true)).toBe(false);
    const more = `${fence}\n`;
    expect(isFenceClosed(pre(more, 0, fence.length), more, true)).toBe(true);
  });

  it("does nothing without positions", () => {
    expect(isFenceClosed(undefined, "```\n```", false)).toBe(false);
  });
});
