import { describe, expect, it, vi } from "vitest";
import { handlePipeEventPayload, subscribePipeEvents } from "./usePipeEventListener";

const payload = {
  schemaVersion: 1,
  eventId: "e1",
  correlationId: "c1",
  sequence: 1,
  workspaceId: "w1",
  kind: "dispatch",
  phase: "flowing",
  fromBinding: "b1",
  toSession: "s2",
  summary: "dispatch",
  createdAt: "2026-12-05T00:00:00.000Z",
};

describe("usePipeEventListener", () => {
  it("forwards validated events to subscribers with endpoint ids", () => {
    const seen = vi.fn();
    const unsubscribe = subscribePipeEvents(seen);
    expect(handlePipeEventPayload(payload)).toBe(true);
    expect(seen).toHaveBeenCalledWith(expect.objectContaining({ eventId: "e1", sourceId: "binding:b1", targetId: "session:s2" }));
    unsubscribe();
    handlePipeEventPayload(payload);
    expect(seen).toHaveBeenCalledTimes(1);
  });

  it("drops malformed payloads and isolates a failing subscriber", () => {
    const seen = vi.fn();
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    const unsubs = [subscribePipeEvents(() => { throw new Error("boom"); }), subscribePipeEvents(seen)];
    expect(handlePipeEventPayload({ ...payload, schemaVersion: 2 })).toBe(false);
    expect(handlePipeEventPayload({ ...payload, kind: "bogus" })).toBe(false);
    expect(seen).not.toHaveBeenCalled();
    expect(handlePipeEventPayload(payload)).toBe(true);
    expect(seen).toHaveBeenCalledTimes(1);
    unsubs.forEach((fn) => fn());
    error.mockRestore();
  });
});
