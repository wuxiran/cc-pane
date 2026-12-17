import "@/i18n";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import type { NotificationRecord } from "@/stores/useNotificationStore";

vi.mock("./useNotificationSessionLocation", () => ({ useNotificationSessionLocation: () => null }));

import NotificationInputCard from "./NotificationInputCard";

const record: NotificationRecord = {
  id: "n1",
  kind: "askInput",
  title: "需要你回答",
  timestamp: 0,
  sessionId: "s1",
  requiresInput: true,
  read: false,
};

function setup() {
  const onRespond = vi.fn(() => Promise.resolve());
  render(
    <TooltipProvider>
      <NotificationInputCard record={record} onDismiss={vi.fn()} sessionAlive onRespond={onRespond} />
    </TooltipProvider>,
  );
  const box = screen.getByRole("textbox") as HTMLInputElement;
  fireEvent.change(box, { target: { value: "你好 世界" } });
  return { box, onRespond };
}

describe("NotificationInputCard 输入法", () => {
  it("打空格只是空格，不发送", () => {
    const { box, onRespond } = setup();
    fireEvent.keyDown(box, { key: " ", code: "Space" });
    expect(onRespond).not.toHaveBeenCalled();
  });

  it("输入法选字那一下（keyCode 229，key 报成 Enter）不发送", () => {
    const { box, onRespond } = setup();
    fireEvent.keyDown(box, { key: "Enter", keyCode: 229 });
    expect(onRespond).not.toHaveBeenCalled();
  });

  it("组字过程中（compositionstart 后、compositionend 前）的回车不发送", () => {
    const { box, onRespond } = setup();
    fireEvent.compositionStart(box);
    fireEvent.keyDown(box, { key: "Enter", keyCode: 13 });
    expect(onRespond).not.toHaveBeenCalled();
  });

  it("组字结束后的普通回车照常发送", async () => {
    vi.useFakeTimers();
    try {
      const { box, onRespond } = setup();
      fireEvent.compositionStart(box);
      fireEvent.compositionEnd(box);
      vi.runAllTimers();
      fireEvent.keyDown(box, { key: "Enter", keyCode: 13 });
      expect(onRespond).toHaveBeenCalledWith("你好 世界");
    } finally {
      vi.useRealTimers();
    }
  });
});
