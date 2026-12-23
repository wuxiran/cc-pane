import { describe, expect, it } from "vitest";
import { makeThread } from "@/test/utils/workbenchFixtures";
import { canvasSearchTotal, searchCanvas } from "./canvasSearch";

const a = makeThread({ id: "a", title: "登录页", project: { path: "/repo/web-app", workspace: "frontend" } });
const b = makeThread({ id: "b", title: "支付接口", project: { path: "/repo/api", workspace: "backend" } });
const c = makeThread({ id: "c", title: "日志", project: { path: "/repo/api", workspace: "backend" } });
const noBook = { zones: [], bindings: {} };

describe("searchCanvas", () => {
  it("空查询 = 没在搜索", () => {
    expect(searchCanvas([a, b], noBook, "   ")).toBeNull();
  });

  it("按卡片标题命中：只有那张卡加框", () => {
    const result = searchCanvas([a, b, c], noBook, "支付")!;
    expect([...result.directCards]).toEqual(["b"]);
    expect([...result.cards]).toEqual(["b"]);
    expect(result.zones.size).toBe(0);
  });

  it("按项目名命中卡片（大小写不敏感）", () => {
    const result = searchCanvas([a, b, c], noBook, "WEB-APP")!;
    expect([...result.directCards]).toEqual(["a"]);
  });

  it("按工作空间名命中区域，区域里的卡都不变暗", () => {
    const result = searchCanvas([a, b, c], noBook, "backend")!;
    expect([...result.zones]).toEqual(["ws:backend"]);
    expect(new Set(result.cards)).toEqual(new Set(["b", "c"]));
  });

  it("按手动区域框名命中，框里绑定的卡也算命中", () => {
    const sheet = { zones: [{ id: "f1", name: "本周冲刺", x: 0, y: 0, width: 400, height: 300 }], bindings: { a: "f1" } };
    const result = searchCanvas([a, b], sheet, "冲刺")!;
    expect([...result.frames]).toEqual(["f1"]);
    expect([...result.cards]).toEqual(["a"]);
    expect(result.directCards.size).toBe(0);
    expect(canvasSearchTotal(result)).toBe(1);
  });

  it("什么都没命中：计数 0", () => {
    const result = searchCanvas([a, b], noBook, "不存在的东西")!;
    expect(canvasSearchTotal(result)).toBe(0);
    expect(result.cards.size).toBe(0);
  });
});
