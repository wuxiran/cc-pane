import i18n from "@/i18n";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import TaskRestartButton from "./TaskRestartButton";

const relaunch = vi.hoisted(() => ({ confirmAndRestartClaudeSession: vi.fn(async () => {}) }));
vi.mock("@/hooks/relaunchClaudeTerminals", () => relaunch);

describe("TaskRestartButton", () => {
  beforeEach(async () => {
    await i18n.changeLanguage("zh-CN");
    relaunch.confirmAndRestartClaudeSession.mockClear();
  });

  it("restarts exactly the errored session of the task card", async () => {
    render(<TaskRestartButton tabId="t1" sessionId="s1" title="cc-pane" />);
    const button = screen.getByRole("button", { name: "重启会话：cc-pane" });
    await userEvent.click(button);
    await waitFor(() => expect(relaunch.confirmAndRestartClaudeSession).toHaveBeenCalledWith("t1", "s1"));
  });
});
