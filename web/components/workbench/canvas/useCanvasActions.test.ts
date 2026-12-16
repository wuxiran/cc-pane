import "@/i18n";
import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { makeThread } from "@/test/utils/workbenchFixtures";
import { ALL_CANVAS_ID, CANVAS_BOOK_STORAGE_KEY } from "@/lib/workbench/canvasBook";
import { CARD_W } from "@/lib/workbench/canvasLayout";
import { resetCanvasModelSharedState, useCanvasModel } from "./useCanvasModel";
import { useCanvasActions } from "./useCanvasActions";

const threads = [makeThread({ id: "a" }), makeThread({ id: "b" }), makeThread({ id: "c" })];

function setup() {
  return renderHook(() => {
    const model = useCanvasModel(threads, true);
    return { model, actions: useCanvasActions(model) };
  });
}

describe("useCanvasActions", () => {
  beforeEach(() => {
    localStorage.removeItem(CANVAS_BOOK_STORAGE_KEY);
    resetCanvasModelSharedState();
  });

  it("绑定成组 → 解散，每步一条带说明的历史，可撤回", async () => {
    const { result } = setup();
    let zoneId: string | null = null;
    act(() => {
      zoneId = result.current.actions.group(["a", "b"]);
    });
    expect(zoneId).not.toBeNull();
    expect(result.current.model.sheet.bindings).toEqual({ a: zoneId, b: zoneId });
    const entries = result.current.model.history.entries;
    expect(entries[entries.length - 1].label).toBe("绑定成组（2 张卡）");

    act(() => result.current.actions.ungroup(zoneId!));
    expect(result.current.model.sheet.zones).toEqual([]);
    expect(result.current.model.sheet.bindings).toEqual({});

    await act(() => result.current.model.history.undo());
    expect(result.current.model.sheet.zones).toHaveLength(1);
  });

  it("排成行；整理只动没绑定的卡，放到所有区域框右边", () => {
    const { result } = setup();
    act(() => result.current.actions.arrange(["a", "b", "c"], "row"));
    const row = result.current.model.positions;
    expect(new Set([row.a.y, row.b.y, row.c.y]).size).toBe(1);

    let zoneId: string | null = null;
    act(() => {
      zoneId = result.current.actions.group(["a"]);
    });
    const bound = result.current.model.positions.a;
    act(() => result.current.actions.tidy(threads));
    const zone = result.current.model.sheet.zones.find((item) => item.id === zoneId)!;
    expect(result.current.model.positions.a).toEqual(bound);
    expect(result.current.model.positions.b.x).toBeGreaterThan(zone.x + zone.width);
    expect(result.current.model.positions.c.x).toBeGreaterThan(zone.x + zone.width - CARD_W);
  });

  it("加到画布：没有目标时新建一张并切过去；移出画布只对自定义画布生效", () => {
    const { result } = setup();
    act(() => result.current.actions.addToCanvas(["a"], null));
    expect(result.current.model.sheet.id).not.toBe(ALL_CANVAS_ID);
    expect(result.current.model.threads.map((thread) => thread.id)).toEqual(["a"]);
    act(() => result.current.actions.removeFromCanvas(["a"]));
    expect(result.current.model.threads).toEqual([]);
  });
});
