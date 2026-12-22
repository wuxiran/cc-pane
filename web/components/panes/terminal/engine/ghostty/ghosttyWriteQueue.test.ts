import { describe, expect, it, vi } from "vitest";
import { GhosttyWriteQueue, MAX_PIECE_LENGTH, SLICE_BUDGET_MS } from "./ghosttyWriteQueue";

const macrotask = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

/** 假时钟：每解析一段耗时 costMs。 */
function setup(costMs: number, onSink?: (data: string, queue: GhosttyWriteQueue) => void) {
  let clock = 0;
  const parsed: string[] = [];
  const onParsed = vi.fn();
  const queue: GhosttyWriteQueue = new GhosttyWriteQueue({
    now: () => clock,
    onParsed,
    sink: (data) => {
      clock += costMs;
      parsed.push(data as string);
      onSink?.(data as string, queue);
    },
  });
  return { queue, parsed, onParsed };
}

describe("GhosttyWriteQueue", () => {
  it("parses small writes synchronously and calls back in a microtask", async () => {
    const { queue, parsed, onParsed } = setup(0.1);
    const done = vi.fn();
    queue.write("a", done);
    expect(parsed).toEqual(["a"]);
    expect(done).not.toHaveBeenCalled();
    await Promise.resolve();
    expect(onParsed).toHaveBeenCalledTimes(1);
    expect(done).toHaveBeenCalledTimes(1);
    queue.dispose();
  });

  it("shares one time budget across a burst of writes, then finishes in order", async () => {
    const { queue, parsed } = setup(SLICE_BUDGET_MS / 4);
    const done: number[] = [];
    for (let i = 0; i < 20; i++) queue.write(String(i), () => done.push(i));
    expect(parsed).toHaveLength(4);
    expect(queue.pendingWrites).toBe(16);
    await vi.waitFor(() => expect(done).toHaveLength(20));
    expect(parsed).toEqual(Array.from({ length: 20 }, (_, i) => String(i)));
    expect(done).toEqual(Array.from({ length: 20 }, (_, i) => i));
    queue.dispose();
  });

  it("splits one huge write without breaking surrogate pairs", async () => {
    const { queue, parsed } = setup(SLICE_BUDGET_MS);
    const text = "x".repeat(MAX_PIECE_LENGTH - 1) + "😀" + "y".repeat(MAX_PIECE_LENGTH);
    await new Promise<void>((resolve) => queue.write(text, resolve));
    expect(parsed.length).toBeGreaterThan(1);
    expect(parsed.join("")).toBe(text);
    expect(parsed[0]).toBe("x".repeat(MAX_PIECE_LENGTH - 1));
    queue.dispose();
  });

  it("flushSync drains the backlog and still reports every callback once", async () => {
    const { queue, parsed } = setup(SLICE_BUDGET_MS);
    const done = vi.fn();
    for (const data of ["a", "b", "c"]) queue.write(data, done);
    expect(parsed).toEqual(["a"]);
    queue.flushSync();
    expect(parsed).toEqual(["a", "b", "c"]);
    await macrotask();
    expect(done).toHaveBeenCalledTimes(3);
    queue.dispose();
  });

  it("keeps order when a parser hook writes again", async () => {
    const { queue, parsed } = setup(0.1, (data, self) => {
      if (data === "a") self.write("nested");
    });
    queue.write("a");
    queue.write("b");
    await macrotask();
    expect(parsed).toEqual(["a", "nested", "b"]);
    queue.dispose();
  });

  it("drops the backlog and callbacks on dispose", async () => {
    const { queue, parsed } = setup(SLICE_BUDGET_MS);
    const done = vi.fn();
    queue.write("a", done);
    queue.write("b", done);
    queue.dispose();
    await macrotask();
    expect(parsed).toEqual(["a"]);
    expect(done).not.toHaveBeenCalled();
  });
});
