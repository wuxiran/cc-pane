// 官方插件 canvas-effects（plugins/canvas-effects）：连线几何——从窗格矩形算管道曲线、合并连线。
import { describe, expect, it } from "vitest";
import {
  collectEdges,
  edgeCurve,
  edgePath,
  eventCurve,
  latestEdgeEvent,
  panePositions,
  pointOnCubicCurve,
  PORT_INSET,
} from "../../../plugins/canvas-effects/src/geometry";
import type { PluginLayoutPane } from "../../../plugins/types/host";

const left = { x: 0, y: 0, width: 400, height: 300 };
const right = { x: 404, y: 0, width: 400, height: 300 };
const bottom = { x: 0, y: 304, width: 400, height: 300 };

function pane(paneId: string, rect: PluginLayoutPane["rect"]): PluginLayoutPane {
  return { paneId, tabId: null, sessionId: null, title: null, parentTabId: null, rect, focused: false, status: "none" };
}

describe("canvas-effects geometry", () => {
  it("connects side-by-side panes horizontally, ports inset from the facing edges", () => {
    const curve = edgeCurve(left, right);
    expect(curve.startX).toBe(400 - PORT_INSET);
    expect(curve.endX).toBe(404 + PORT_INSET);
    // 纵向重叠区的中线，两端同高
    expect(curve.startY).toBe(150);
    expect(curve.endY).toBe(150);
    // 控制点只沿水平方向偏移，至少 32px
    expect(curve.control1X - curve.startX).toBeGreaterThanOrEqual(32);
    expect(curve.control1Y).toBe(curve.startY);
    expect(curve.endX - curve.control2X).toBeGreaterThanOrEqual(32);
  });

  it("runs right-to-left when the target is on the left", () => {
    const curve = edgeCurve(right, left);
    expect(curve.startX).toBe(404 + PORT_INSET);
    expect(curve.endX).toBe(400 - PORT_INSET);
    expect(curve.control1X).toBeLessThan(curve.startX);
  });

  it("connects stacked panes vertically", () => {
    const curve = edgeCurve(left, bottom);
    expect(curve.startY).toBe(300 - PORT_INSET);
    expect(curve.endY).toBe(304 + PORT_INSET);
    expect(curve.startX).toBe(200);
    expect(curve.endX).toBe(200);
    expect(curve.control1X).toBe(curve.startX);
    expect(curve.control1Y).toBeGreaterThan(curve.startY);
  });

  it("uses pane centres when the panes do not overlap on the cross axis", () => {
    const far = { x: 900, y: 500, width: 200, height: 100 };
    const curve = edgeCurve(left, far);
    expect(curve.startY).toBe(150);
    expect(curve.endY).toBe(550);
  });

  it("caps the inset at a quarter of a narrow pane", () => {
    const narrow = { x: 404, y: 0, width: 40, height: 300 };
    expect(edgeCurve(left, narrow).endX).toBe(404 + 10);
  });

  it("formats a cubic SVG path and samples its endpoints", () => {
    const curve = edgeCurve(left, right);
    expect(edgePath(left, right)).toBe(
      `M ${curve.startX} ${curve.startY} C ${curve.control1X} ${curve.control1Y}, ${curve.control2X} ${curve.control2Y}, ${curve.endX} ${curve.endY}`,
    );
    expect(pointOnCubicCurve(curve, 0)).toEqual({ x: curve.startX, y: curve.startY });
    expect(pointOnCubicCurve(curve, 1)).toEqual({ x: curve.endX, y: curve.endY });
    expect(pointOnCubicCurve(curve, 2)).toEqual({ x: curve.endX, y: curve.endY });
    const mid = pointOnCubicCurve(curve, 0.5);
    expect(mid.x).toBeCloseTo((curve.startX + curve.endX) / 2);
  });

  it("only keeps measured panes", () => {
    const positions = panePositions([pane("a", left), pane("b", { x: 0, y: 0, width: 0, height: 0 })]);
    expect(Object.keys(positions)).toEqual(["a"]);
  });

  it("merges layout edges with pipe-event pairs, once per pane pair", () => {
    const positions = { a: left, b: right, c: bottom };
    const edges = collectEdges(
      [{ fromPaneId: "a", toPaneId: "b" }, { fromPaneId: "a", toPaneId: "missing" }],
      [
        { fromPaneId: "b", toPaneId: "a" }, // 反方向，同一对
        { fromPaneId: "a", toPaneId: "c" },
        { fromPaneId: "c", toPaneId: "c" }, // 自己连自己
        { fromPaneId: null, toPaneId: "a" },
      ],
      positions,
    );
    expect(edges.map((edge) => edge.id)).toEqual(["a->b", "a->c"]);
    expect(collectEdges([], [], positions)).toEqual([]);
  });

  it("finds the latest event on an edge in either direction and follows its direction", () => {
    const positions = { a: left, b: right };
    const edge = { id: "a->b", fromPaneId: "a", toPaneId: "b" };
    const events = [
      { fromPaneId: "a", toPaneId: "b", sequence: 1 },
      { fromPaneId: "b", toPaneId: "a", sequence: 3 },
      { fromPaneId: "a", toPaneId: "x", sequence: 9 },
    ];
    const latest = latestEdgeEvent(edge, events);
    expect(latest?.sequence).toBe(3);
    const curve = eventCurve(latest!, positions)!;
    expect(curve.startX).toBeGreaterThan(curve.endX);
    expect(eventCurve({ fromPaneId: "a", toPaneId: "gone" }, positions)).toBeNull();
  });
});
