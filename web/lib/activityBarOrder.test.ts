import { describe, expect, it } from "vitest";
import { moveActivityItem, orderActivityItems } from "./activityBarOrder";

const DEFAULTS = ["a", "b", "c", "d"];

describe("activityBarOrder", () => {
  it("没拖过就是默认顺序；往上、往下拖都落在目标位置", () => {
    expect(orderActivityItems([], DEFAULTS)).toEqual(DEFAULTS);
    expect(moveActivityItem([], DEFAULTS, "d", "b")).toEqual(["a", "d", "b", "c"]);
    expect(moveActivityItem([], DEFAULTS, "a", "c")).toEqual(["b", "c", "a", "d"]);
  });

  it("新出现的图标跟在默认的前一个后面，隐藏再显示的回到原位", () => {
    expect(orderActivityItems(["c", "a"], DEFAULTS)).toEqual(["c", "d", "a", "b"]);
    const saved = ["d", "c", "b", "a"];
    const whileHidden = moveActivityItem(saved, ["a", "b", "d"], "a", "d");
    expect(orderActivityItems(whileHidden, DEFAULTS)).toEqual(["a", "d", "c", "b"]);
  });
});
