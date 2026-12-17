import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { makeThread } from "@/test/utils/workbenchFixtures";
import { ALL_CANVAS_ID, CANVAS_BOOK_STORAGE_KEY } from "@/lib/workbench/canvasBook";
import type { TaskThread } from "@/types/workbench";
import { getCanvasBook, resetCanvasStore, setCanvasBook } from "./canvasStore";
import { runCanvasCommand, type CanvasCommand, type CanvasCommandEnv } from "./canvasCommands";

const threads: TaskThread[] = [
  makeThread({ id: "a", title: "Alpha" }),
  makeThread({ id: "b", title: "Beta", project: { path: "/repo/beta", workspace: "ws-b" } }),
  makeThread({ id: "c", title: "Gamma" }),
];

function env(focus: (taskId: string) => void = () => undefined): CanvasCommandEnv {
  return { threads: async () => threads, focus };
}

async function run(command: CanvasCommand, focus?: (taskId: string) => void) {
  const reply = await runCanvasCommand(command, env(focus));
  return reply as Record<string, any>;
}

function sheet(id: string) {
  return getCanvasBook().sheets.find((item) => item.id === id)!;
}

beforeEach(() => {
  localStorage.removeItem(CANVAS_BOOK_STORAGE_KEY);
  resetCanvasStore();
});

afterEach(() => {
  resetCanvasStore();
});

describe("canvas commands", () => {
  it("get：默认当前画布，列出卡片、画布标签和开关", async () => {
    const reply = await run({ op: "get" });
    expect(reply.ok).toBe(true);
    expect(reply.activeSheetId).toBe(ALL_CANVAS_ID);
    expect(reply.sheet.allTasks).toBe(true);
    expect(reply.sheet.cards.map((card: { taskId: string }) => card.taskId)).toEqual(["a", "b", "c"]);
    expect(reply.sheet.cards[1]).toMatchObject({ title: "Beta", workspace: "ws-b", project: "/repo/beta" });
    expect(reply.sheets[0]).toMatchObject({ id: ALL_CANVAS_ID, taskCount: 3, active: true });
  });

  it("get：未知画布报错", async () => {
    const reply = await run({ op: "get", sheetId: "nope" });
    expect(reply.ok).toBe(false);
    expect(reply.error).toContain("nope");
  });

  it("create_sheet 建画布并切过去，卡片有位置；未知任务报错", async () => {
    const reply = await run({ op: "create_sheet", name: "后端", taskIds: ["a", "b"] });
    expect(reply.ok).toBe(true);
    const created = getCanvasBook().sheets.find((item) => item.name === "后端")!;
    expect(getCanvasBook().activeId).toBe(created.id);
    expect(created.taskIds).toEqual(["a", "b"]);
    expect(Object.keys(created.positions).sort()).toEqual(["a", "b"]);
    expect(reply.sheet.cards.every((card: { x: number | null }) => card.x !== null)).toBe(true);

    const bad = await run({ op: "create_sheet", name: "x", taskIds: ["zzz"] });
    expect(bad).toMatchObject({ ok: false });
    expect(bad.error).toContain("zzz");
  });

  it("switch_sheet 切换；未知画布报错", async () => {
    await run({ op: "create_sheet", name: "s1", taskIds: ["a"] });
    expect((await run({ op: "switch_sheet", sheetId: ALL_CANVAS_ID })).ok).toBe(true);
    expect(getCanvasBook().activeId).toBe(ALL_CANVAS_ID);
    expect((await run({ op: "switch_sheet", sheetId: "missing" })).ok).toBe(false);
  });

  it("add_tasks / remove_tasks 改指定画布；「全部任务」不能增删", async () => {
    await run({ op: "create_sheet", name: "s1", taskIds: ["a"] });
    const id = getCanvasBook().activeId;
    await run({ op: "add_tasks", sheetId: id, taskIds: ["c"] });
    expect(sheet(id).taskIds).toEqual(["a", "c"]);
    expect(sheet(id).positions.c).toBeDefined();
    await run({ op: "remove_tasks", taskIds: ["a"] });
    expect(sheet(id).taskIds).toEqual(["c"]);

    expect((await run({ op: "remove_tasks", taskIds: ["b"] })).ok).toBe(false);
    expect((await run({ op: "add_tasks", sheetId: ALL_CANVAS_ID, taskIds: ["a"] })).ok).toBe(false);
    expect((await run({ op: "add_tasks", taskIds: ["ghost"] })).ok).toBe(false);
  });

  it("move_cards 改位置并关掉自动整理（同手动拖卡）", async () => {
    setCanvasBook((book) => ({ ...book, autoTidy: true }));
    const reply = await run({ op: "move_cards", moves: [{ taskId: "a", x: 1234, y: 567 }] });
    expect(reply.ok).toBe(true);
    expect(sheet(ALL_CANVAS_ID).positions.a).toEqual({ x: 1234, y: 567 });
    expect(getCanvasBook().autoTidy).toBe(false);
    expect((await run({ op: "move_cards", moves: [{ taskId: "ghost", x: 0, y: 0 }] })).ok).toBe(false);
  });

  it("tidy 给所有卡排位置；set_auto_tidy 打开时立即整理", async () => {
    await run({ op: "move_cards", moves: [{ taskId: "a", x: 9999, y: 9999 }] });
    await run({ op: "tidy" });
    expect(sheet(ALL_CANVAS_ID).positions.a).not.toEqual({ x: 9999, y: 9999 });
    expect(Object.keys(sheet(ALL_CANVAS_ID).positions).sort()).toEqual(["a", "b", "c"]);

    await run({ op: "move_cards", moves: [{ taskId: "b", x: 8888, y: 8888 }] });
    await run({ op: "set_auto_tidy", value: true });
    expect(getCanvasBook().autoTidy).toBe(true);
    expect(sheet(ALL_CANVAS_ID).positions.b).not.toEqual({ x: 8888, y: 8888 });
    await run({ op: "set_auto_tidy", value: false });
    expect(getCanvasBook().autoTidy).toBe(false);
  });

  it("create_zone 建区域框并绑定；bind / unbind 改绑定；未知区域报错", async () => {
    const reply = await run({ op: "create_zone", name: "前端", taskIds: ["a", "b"] });
    expect(reply.ok).toBe(true);
    const zoneId = reply.zoneId as string;
    const current = sheet(ALL_CANVAS_ID);
    expect(current.zones.map((zone) => zone.name)).toEqual(["前端"]);
    expect(current.bindings).toEqual({ a: zoneId, b: zoneId });
    expect(reply.sheet.zones[0].taskIds.sort()).toEqual(["a", "b"]);

    await run({ op: "bind", zoneId, taskIds: ["c"] });
    expect(sheet(ALL_CANVAS_ID).bindings.c).toBe(zoneId);
    await run({ op: "unbind", taskIds: ["a"] });
    expect(sheet(ALL_CANVAS_ID).bindings.a).toBeUndefined();

    expect((await run({ op: "bind", zoneId: "zz", taskIds: ["a"] })).ok).toBe(false);
    expect((await run({ op: "unbind", taskIds: ["a"] })).ok).toBe(false);
    expect((await run({ op: "create_zone", name: "x", taskIds: ["ghost"] })).ok).toBe(false);
  });

  it("focus 交给聚焦回调；未知任务报错且不聚焦", async () => {
    const focus = vi.fn();
    const reply = await run({ op: "focus", taskId: "b" }, focus);
    expect(reply).toMatchObject({ ok: true, focused: "b" });
    expect(focus).toHaveBeenCalledWith("b");

    const missing = vi.fn();
    expect((await run({ op: "focus", taskId: "ghost" }, missing)).ok).toBe(false);
    expect(missing).not.toHaveBeenCalled();
  });

  it("未知 op 报错", async () => {
    const reply = await run({ op: "explode" } as unknown as CanvasCommand);
    expect(reply.ok).toBe(false);
    expect(reply.error).toContain("explode");
  });
});
