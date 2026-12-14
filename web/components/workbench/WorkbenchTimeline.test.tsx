import "@/i18n";
import { render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { HOUR_MS, MINUTE_MS } from "@/lib/workbench/threads";
import { iso, makeSession, makeThread, T0 } from "@/test/utils/workbenchFixtures";
import { usePanesStore } from "@/stores";
import type { TabAcrossLayoutsLocation } from "@/stores/panesStoreTypes";
import { WorkbenchTimeline } from "./WorkbenchTimeline";

const originalFind = usePanesStore.getState().findTabBySessionAcrossLayouts;

/** 假装 sessionId → 某个布局里的某个标签；没列出的会话不在任何布局。 */
function placeSessions(places: Record<string, { layoutId: string; layoutName: string; title: string }>) {
  usePanesStore.setState({
    findTabBySessionAcrossLayouts: (sessionId: string) => {
      const place = places[sessionId];
      if (!place) return null;
      return {
        layoutId: place.layoutId,
        layoutName: place.layoutName,
        tab: { title: place.title },
      } as unknown as TabAcrossLayoutsLocation;
    },
  });
}

function renderTimeline(threads: Parameters<typeof WorkbenchTimeline>[0]["threads"]) {
  return render(
    <WorkbenchTimeline threads={threads} now={T0 + 2 * HOUR_MS} selectedTaskId={null} onSelectTask={() => {}} onOpenTask={() => {}} />,
  );
}

const leader = makeSession({ sessionId: "leader", joinedAt: iso(T0) });
const worker = makeSession({ sessionId: "w1", cli: "codex", role: "worker", joinedAt: iso(T0 + 30 * MINUTE_MS) });
const orchestrated = makeThread({ id: "O", title: "重构编排", sessions: [leader, worker] });
const other = makeThread({ id: "X", title: "别的事", sessions: [makeSession({ sessionId: "other", joinedAt: iso(T0 + 10 * MINUTE_MS) })] });

describe("WorkbenchTimeline worker 泳道", () => {
  beforeEach(() => placeSessions({}));
  afterEach(() => usePanesStore.setState({ findTabBySessionAcrossLayouts: originalFind }));

  it("worker 泳道缩进挂在 leader 泳道下，连接线说明是谁派出的", () => {
    placeSessions({
      leader: { layoutId: "L1", layoutName: "主布局", title: "leader 窗格" },
      other: { layoutId: "L1", layoutName: "主布局", title: "别的窗格" },
    });
    renderTimeline([orchestrated, other]);
    const lanes = screen.getAllByTestId("workbench-timeline-lane");
    // leader 最早开始排第一，worker 紧跟其后（而不是按开始时间排到「别的窗格」后面）
    expect(lanes.map((lane) => lane.getAttribute("data-depth"))).toEqual(["0", "1", "0"]);
    expect(lanes[0]).toHaveTextContent("leader 窗格");
    expect(lanes[1]).toHaveAttribute("data-role", "worker");
    expect(lanes[1]).toHaveTextContent("worker · codex");
    expect(lanes[2]).toHaveTextContent("别的窗格");
    expect(screen.getByRole("img", { name: "leader 窗格 派出的 worker" })).toBeInTheDocument();
  });

  it("worker 在别的布局里：仍归到 leader 的组，标出它实际在哪", () => {
    placeSessions({
      leader: { layoutId: "L1", layoutName: "主布局", title: "leader 窗格" },
      w1: { layoutId: "L2", layoutName: "worker 布局", title: "子任务 1" },
    });
    renderTimeline([orchestrated]);
    expect(screen.queryByText("worker 布局")).not.toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "主布局" })).toBeInTheDocument();
    const lanes = screen.getAllByTestId("workbench-timeline-lane");
    expect(lanes[1]).toHaveTextContent("子任务 1");
    expect(lanes[1]).toHaveTextContent("worker");
    expect(lanes[1]).toHaveTextContent("在「worker 布局」");
  });

  it("没有 leader 的 worker 留在顶层，不画连接线", () => {
    renderTimeline([makeThread({ id: "O", sessions: [worker] })]);
    const lanes = screen.getAllByTestId("workbench-timeline-lane");
    expect(lanes).toHaveLength(1);
    expect(lanes[0]).toHaveAttribute("data-depth", "0");
    expect(screen.queryByRole("img")).not.toBeInTheDocument();
  });
});
