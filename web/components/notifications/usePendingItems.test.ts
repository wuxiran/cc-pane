import { describe, expect, it } from "vitest";
import { makeThread, needsYouThread, T0 } from "@/test/utils/workbenchFixtures";
import { collectPendingItems } from "./usePendingItems";

describe("collectPendingItems", () => {
  it("任务已经列出的会话不重复列；没挂任务的等待会话排在前面", () => {
    const threads = [needsYouThread("a", "reply", T0), makeThread({ state: "running" })];
    const items = collectPendingItems(threads, ["a-s", "loose"]);
    expect(items.map((item) => item.key)).toEqual(["session:loose", "task:a"]);
  });
});
