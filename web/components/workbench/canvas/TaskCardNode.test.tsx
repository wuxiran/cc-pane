import { describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import { ReactFlowProvider } from "@xyflow/react";
import type { TaskThread } from "@/types/workbench";
import { T0, iso, makeSession, makeThread } from "@/test/utils/workbenchFixtures";
import { TaskCardNode, type TaskCardData } from "./TaskCardNode";
import { threadClis } from "../TaskCliIcons";

vi.mock("../useMachineResolver", () => ({
  useMachineResolver: () => () => ({ kind: "local", label: "local" }),
}));

function renderCard(thread: TaskThread, extra: Partial<TaskCardData> = {}, selected = false) {
  const data: TaskCardData = {
    thread,
    far: false,
    now: T0,
    dimmed: false,
    flash: false,
    titles: new Map(),
    onMarkDone: () => {},
    ...extra,
  };
  const props = { id: thread.id, data, selected, width: 260, height: 120 } as unknown as Parameters<typeof TaskCardNode>[0];
  return render(
    <ReactFlowProvider>
      <TaskCardNode {...props} />
    </ReactFlowProvider>,
  );
}

describe("TaskCardNode CLI 图标", () => {
  it("显示每个不同 CLI 的图标，主会话在前", () => {
    const thread = makeThread({
      sessions: [
        makeSession({ sessionId: "w", cli: "codex", role: "worker", alive: true }),
        makeSession({ sessionId: "m", cli: "claude", role: "main", alive: true }),
        makeSession({ sessionId: "w2", cli: "codex", role: "worker", alive: false }),
      ],
    });
    renderCard(thread);
    const icons = screen.getByTestId("workbench-cli-icons");
    const brands = Array.from(icons.querySelectorAll("[data-cli-brand]")).map((el) => el.getAttribute("data-cli-brand"));
    expect(brands).toEqual(["claude", "codex"]);
    expect(icons.getAttribute("title")).toContain("Codex");
  });

  it("没有会话也没有待认领 CLI 时不显示", () => {
    renderCard(makeThread({ sessions: [] }));
    expect(screen.queryByTestId("workbench-cli-icons")).toBeNull();
  });

  it("没会话时退回待认领的 CLI；同角色按活着、再按最近排", () => {
    expect(threadClis({ sessions: [], pendingCli: "gemini" })).toEqual(["gemini"]);
    expect(
      threadClis({
        pendingCli: null,
        sessions: [
          makeSession({ cli: "claude", role: "worker", alive: false, joinedAt: iso(T0 + 5000) }),
          makeSession({ cli: "gemini", role: "worker", alive: false, joinedAt: iso(T0 + 9000) }),
          makeSession({ cli: "codex", role: "worker", alive: true, joinedAt: iso(T0) }),
        ],
      }),
    ).toEqual(["codex", "gemini", "claude"]);
  });
});

describe("TaskCardNode 会话全关时虚化", () => {
  it("会话都不活着：卡片虚化，悬停恢复，且不用 opacity 过渡", () => {
    renderCard(makeThread({ state: "done", sessions: [makeSession({ alive: false })] }));
    const card = screen.getByTestId("workbench-task-card");
    expect(card.dataset.closed).toBe("true");
    expect(card.className).toContain("opacity-[0.55]");
    expect(card.className).toContain("hover:opacity-100");
    expect(card.className).not.toMatch(/transition-(opacity|all)\b/);
  });

  it("仍有活会话（哪怕已搁置）不虚化", () => {
    renderCard(makeThread({ state: "parked", sessions: [makeSession({ alive: true })] }));
    const card = screen.getByTestId("workbench-task-card");
    expect(card.dataset.closed).toBeUndefined();
    expect(card.className).not.toContain("opacity-[0.55]");
  });

  it("选中时不虚化", () => {
    renderCard(makeThread({ state: "done", sessions: [makeSession({ alive: false })] }), {}, true);
    expect(screen.getByTestId("workbench-task-card").className).not.toContain("opacity-[0.55]");
  });
});
