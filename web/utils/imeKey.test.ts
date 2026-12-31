import { afterEach, describe, expect, it } from "vitest";
import { isImeKeyEvent } from "./imeKey";

const input = document.createElement("input");
const other = document.createElement("input");
document.body.append(input, other);

function key(target: HTMLElement, init: KeyboardEventInit = {}): boolean {
  let result = false;
  const listener = (event: KeyboardEvent) => { result = isImeKeyEvent(event); };
  target.addEventListener("keydown", listener, { once: true });
  target.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, ...init }));
  return result;
}
const composition = (type: string, target = input) => target.dispatchEvent(new CompositionEvent(type, { bubbles: true }));
const nextTask = () => new Promise((resolve) => setTimeout(resolve, 0));

afterEach(async () => {
  composition("compositionend");
  await nextTask();
});

describe("isImeKeyEvent", () => {
  it("lets ordinary keys through", () => {
    expect(key(input)).toBe(false);
  });

  it("holds keys that belong to the input method", () => {
    expect(key(input, { isComposing: true })).toBe(true);
    expect(key(input, { keyCode: 229 })).toBe(true);
  });

  it("holds the key that confirms a candidate, only in that input and only for that moment", async () => {
    composition("compositionstart");
    expect(key(input)).toBe(true);
    expect(key(other)).toBe(false);
    composition("compositionend");
    expect(key(input)).toBe(true);
    await nextTask();
    expect(key(input)).toBe(false);
  });

  it("does not stay stuck when focus leaves before the composition ends", () => {
    composition("compositionstart");
    input.dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
    expect(key(input)).toBe(false);
  });
});
