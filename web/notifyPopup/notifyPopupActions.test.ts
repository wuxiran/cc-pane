import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { emitTo } from "@tauri-apps/api/event";

const submitToSession = vi.fn();
vi.mock("@/services/terminalService", () => ({
  terminalService: { submitToSession: (...args: unknown[]) => submitToSession(...args) },
}));

import type { NotifyPopupCard } from "@/services/notifyPopupService";
import {
  dismissCard,
  dismissCards,
  goToLayoutCard,
  popOutCard,
  replyToCard,
  requestDirectory,
  viewCard,
} from "./notifyPopupActions";

const card: NotifyPopupCard = {
  id: "n1",
  sessionId: "s1",
  category: "completed",
  kind: "turn_end",
  title: "done",
  timestamp: 1,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset().mockResolvedValue(undefined);
  vi.mocked(emitTo).mockReset().mockResolvedValue(undefined);
  submitToSession.mockReset().mockResolvedValue(undefined);
});

describe("notify-popup 卡片按钮", () => {
  it("查看：请主窗口定位该会话，然后关闭这张卡", async () => {
    await viewCard(card);
    expect(emitTo).toHaveBeenCalledWith("main", "notify-popup:view", { sessionId: "s1" });
    expect(invoke).toHaveBeenCalledWith("dismiss_notify_popup_card", { id: "n1" });
  });

  it("弹出终端：请主窗口弹出该会话所在标签，然后关闭这张卡", async () => {
    await popOutCard(card);
    expect(emitTo).toHaveBeenCalledWith("main", "notify-popup:pop-out", { sessionId: "s1" });
    expect(invoke).toHaveBeenCalledWith("dismiss_notify_popup_card", { id: "n1" });
  });

  it("去布局：请主窗口切到该会话所在布局（已弹出则收回），然后关闭这张卡", async () => {
    await goToLayoutCard(card);
    expect(emitTo).toHaveBeenCalledWith("main", "notify-popup:go-to-layout", { sessionId: "s1" });
    expect(invoke).toHaveBeenCalledWith("dismiss_notify_popup_card", { id: "n1" });
  });

  it("关闭 / 全部关闭只动后端队列，不打扰主窗口", async () => {
    await dismissCard(card);
    await dismissCards([{ id: "a" }, { id: "b" }]);
    expect(invoke).toHaveBeenCalledWith("dismiss_notify_popup_card", { id: "n1" });
    expect(invoke).toHaveBeenCalledWith("dismiss_notify_popup_card", { id: "a" });
    expect(invoke).toHaveBeenCalledWith("dismiss_notify_popup_card", { id: "b" });
    expect(emitTo).not.toHaveBeenCalled();
  });

  it("继续提问：走与主窗口通知卡同一条 submitToSession 路径", async () => {
    await replyToCard(card, "继续");
    expect(submitToSession).toHaveBeenCalledWith("s1", "继续");
  });

  it("挂载时向主窗口要会话目录", async () => {
    await requestDirectory();
    expect(emitTo).toHaveBeenCalledWith("main", "notify-popup:request-directory");
  });
});
