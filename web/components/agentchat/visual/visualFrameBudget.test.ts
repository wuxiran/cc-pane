import { afterEach, describe, expect, it } from "vitest";
import { acquireVisualFrame, hideVisualFrame, MAX_LIVE_VISUAL_FRAMES, releaseVisualFrame } from "./visualFrameBudget";

const used: symbol[] = [];
function frame(name: string) {
  const id = Symbol(name);
  used.push(id);
  const state = { id, live: false, show: (force = false) => acquireVisualFrame(id, (live) => { state.live = live; }, force) };
  return state;
}
afterEach(() => used.splice(0).forEach(releaseVisualFrame));

describe("visual frame budget", () => {
  it("evicts off-screen frames first and never exceeds the cap", () => {
    const frames = Array.from({ length: MAX_LIVE_VISUAL_FRAMES }, (_, index) => frame(`f${index}`));
    frames.forEach((item) => item.show());
    hideVisualFrame(frames[2].id);
    expect(frames[2].live).toBe(true);
    const extra = frame("extra");
    extra.show();
    expect(extra.live).toBe(true);
    expect(frames.map((item) => item.live)).toEqual(frames.map((_, index) => index !== 2));
  });

  it("queues when everything is on screen, then takes a freed slot", () => {
    const frames = Array.from({ length: MAX_LIVE_VISUAL_FRAMES }, (_, index) => frame(`f${index}`));
    frames.forEach((item) => item.show());
    const extra = frame("extra");
    extra.show();
    expect(extra.live).toBe(false);
    releaseVisualFrame(frames[0].id);
    expect(extra.live).toBe(true);
  });

  it("lets an explicit request replace the oldest frame", () => {
    const frames = Array.from({ length: MAX_LIVE_VISUAL_FRAMES }, (_, index) => frame(`f${index}`));
    frames.forEach((item) => item.show());
    const extra = frame("extra");
    extra.show(true);
    expect(extra.live).toBe(true);
    expect(frames[0].live).toBe(false);
  });
});
