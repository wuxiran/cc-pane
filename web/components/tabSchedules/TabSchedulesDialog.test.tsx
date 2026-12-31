import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import i18n from "@/i18n";
import TabBadgeDots from "@/components/panes/TabBadgeDots";
import { TabCloseConfirmDialog } from "@/components/panes/TabCloseConfirmDialog";
import { TooltipProvider } from "@/components/ui/tooltip";
import { createPanel } from "@/lib/paneTree";
import { usePanesStore } from "@/stores/usePanesStore";
import { useTabSchedulesStore } from "@/stores/useTabSchedulesStore";
import { mockTauriInvoke, resetTauriInvoke } from "@/test/utils/mockTauriInvoke";
import { makeTabSchedule } from "@/test/utils/tabSchedule";
import type { Panel, Tab } from "@/types";
import type { TabSchedule } from "@/types/tabSchedule";
import TabSchedulesDialog from "./TabSchedulesDialog";
import { useTabScheduleDialogStore } from "./tabScheduleDialogStore";

let rows: TabSchedule[] = [];

function openTab(overrides: Partial<Tab> = {}) {
  const tab = {
    id: "tab-1", title: "修 bug", contentType: "terminal", projectId: "p", projectPath: "/repo", sessionId: "s1", cliTool: "claude",
    terminalRootPane: { type: "leaf", id: "leaf-1", sessionId: "s1" }, activeTerminalPaneId: "leaf-1", ...overrides,
  } as Tab;
  const rootPane = createPanel(tab) as Panel;
  usePanesStore.setState({
    rootPane, activePaneId: rootPane.id, currentLayoutId: "l1",
    layouts: [{ id: "l1", name: "l1", kind: "normal", rootPane, activePaneId: rootPane.id }],
  });
}
const callArgs = (cmd: string) => vi.mocked(invoke).mock.calls.filter(([name]) => name === cmd).map(([, args]) => args);
const show = () => render(<TooltipProvider><TabSchedulesDialog tabId="tab-1" /></TooltipProvider>);

beforeAll(async () => { await i18n.changeLanguage("en"); });
beforeEach(() => {
  resetTauriInvoke();
  rows = [];
  mockTauriInvoke({
    tab_schedule_list: () => rows,
    workbench_preview_schedule: { summary: "", next: ["2026-12-30T10:00:00Z"] },
    tab_schedule_create: (_cmd: string, args?: Record<string, unknown>) => {
      rows = [makeTabSchedule(args!.request as Partial<TabSchedule>)];
      return rows[0];
    },
    tab_schedule_update: null,
    tab_schedule_set_enabled: null,
    tab_schedule_run_now: null,
    tab_schedule_delete: null,
  });
  useTabSchedulesStore.setState({ schedules: [] });
  useTabScheduleDialogStore.setState({ tabId: "tab-1" });
  openTab();
});

describe("TabSchedulesDialog", () => {
  it("新建：内容必填，带上标签 / 会话 / CLI，保存后回到列表", async () => {
    const user = userEvent.setup();
    show();
    await user.click(screen.getByRole("button", { name: "Add schedule" }));
    const save = screen.getByRole("button", { name: "Add" });
    await waitFor(() => expect(callArgs("workbench_preview_schedule")).not.toHaveLength(0));
    expect(save).toBeDisabled();
    fireEvent.change(screen.getByLabelText("Message to send"), { target: { value: " check CI " } });
    await waitFor(() => expect(save).toBeEnabled());
    await user.click(save);
    expect(callArgs("tab_schedule_create")).toEqual([{ request: {
      tabId: "tab-1", tabTitle: "修 bug", tabKind: "terminal", paneId: null, sessionId: "s1", projectPath: "/repo", cliTool: "claude",
      name: null, prompt: "check CI", rule: { kind: "interval", every: 30, unit: "minutes", days: [] },
      options: { missed: "catch_up", overlap: "skip" }, enabled: true,
    } }]);
    expect(await screen.findByTestId("tab-schedule")).toHaveTextContent("check CI");
  });

  it("普通 shell 标签的输入框写明是命令，且没有「新开会话」", async () => {
    openTab({ cliTool: "none" });
    const user = userEvent.setup();
    show();
    await user.click(screen.getByRole("button", { name: "Add schedule" }));
    expect(screen.getByLabelText("Command to run")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "More options" }));
    await user.click(screen.getByRole("combobox", { name: "When the last run is still going" }));
    const options = (await screen.findAllByRole("option")).map((option) => option.textContent);
    expect(options).toEqual(["Skip", "Queue until it finishes"]);
  });

  it("分屏标签新建时钉在当前活动的那一格", async () => {
    openTab({
      terminalRootPane: { type: "split", id: "sp", direction: "horizontal", sizes: [50, 50], children: [
        { type: "leaf", id: "leaf-1", sessionId: "s1", cliTool: "claude" }, { type: "leaf", id: "leaf-2", sessionId: "s2", cliTool: "none" },
      ] }, activeTerminalPaneId: "leaf-2",
    });
    const user = userEvent.setup();
    show();
    await user.click(screen.getByRole("button", { name: "Add schedule" }));
    expect(screen.getByTestId("tab-schedule-pane")).toHaveTextContent("Pane 2 · Shell");
    fireEvent.change(screen.getByLabelText("Command to run"), { target: { value: "git fetch" } });
    const save = screen.getByRole("button", { name: "Add" });
    await waitFor(() => expect(save).toBeEnabled());
    await user.click(save);
    expect(callArgs("tab_schedule_create")).toEqual([{ request: expect.objectContaining({ paneId: "leaf-2", sessionId: "s2", cliTool: null }) }]);
  });

  it("编辑带回原值，整条替换内容、不动目标标签", async () => {
    rows = [makeTabSchedule({ name: "CI", rule: { kind: "daily", times: ["09:00"] } })];
    useTabSchedulesStore.setState({ schedules: rows });
    const user = userEvent.setup();
    show();
    await user.click(screen.getByRole("button", { name: "Edit" }));
    expect(screen.getByLabelText("Name (optional)")).toHaveValue("CI");
    fireEvent.change(screen.getByLabelText("Message to send"), { target: { value: "new text" } });
    const save = screen.getByRole("button", { name: "Save" });
    await waitFor(() => expect(save).toBeEnabled());
    await user.click(save);
    expect(callArgs("tab_schedule_update")).toEqual([{ id: "ts-1", request: {
      name: "CI", prompt: "new text", rule: { kind: "daily", times: ["09:00"] }, options: { missed: "catch_up", overlap: "skip" },
    } }]);
  });

  it("列表：摘要、最近运行，以及立即运行 / 暂停 / 删除", async () => {
    rows = [makeTabSchedule({ recentRuns: [{
      id: "r", scheduleId: "ts-1", tabId: "tab-1", scheduledFor: "", firedAt: "2026-12-30T09:00:00Z", status: "failed", detail: "not running", trigger: "schedule",
    }] })];
    useTabSchedulesStore.setState({ schedules: rows });
    const user = userEvent.setup();
    show();
    const row = screen.getByTestId("tab-schedule");
    expect(row).toHaveTextContent("every 30 min");
    expect(within(row).getByTestId("tab-schedule-run")).toHaveTextContent("Failed · not running");
    for (const [name, cmd, args] of [
      ["Run now", "tab_schedule_run_now", { id: "ts-1" }],
      ["Pause", "tab_schedule_set_enabled", { id: "ts-1", enabled: false }],
      ["Delete", "tab_schedule_delete", { id: "ts-1" }],
    ] as const) {
      await user.click(within(row).getByRole("button", { name }));
      await waitFor(() => expect(callArgs(cmd)).toEqual([args]));
      await waitFor(() => expect(within(row).getByRole("button", { name })).toBeEnabled());
    }
  });

  it("弹窗开着时标签被关掉就收起", async () => {
    show();
    act(() => openTab({ id: "other" }));
    await waitFor(() => expect(useTabScheduleDialogStore.getState().tabId).toBeNull());
  });
});

describe("标签时钟与关闭确认", () => {
  it("有还会触发的定时才画时钟，点开弹窗", () => {
    useTabScheduleDialogStore.setState({ tabId: null });
    useTabSchedulesStore.setState({ schedules: [makeTabSchedule({ active: false })] });
    render(<TabBadgeDots tabId="tab-1" t={i18n.getFixedT(null, "panes")} />);
    expect(screen.queryByTestId("tab-schedule-indicator")).not.toBeInTheDocument();
    act(() => useTabSchedulesStore.setState({ schedules: [makeTabSchedule()] }));
    const clock = screen.getByTestId("tab-schedule-indicator");
    expect(clock).toHaveAccessibleName(/^Schedules: 1 · next /);
    fireEvent.click(clock);
    expect(useTabScheduleDialogStore.getState().tabId).toBe("tab-1");
  });

  it("确认框逐条列出定时，说明停下后重开会恢复", () => {
    const guard = (id: string, prompt: string) => ({ kind: "scheduled" as const, tabId: "tab-1", tabTitle: "修 bug", schedule: makeTabSchedule({ id, prompt }) });
    render(<TabCloseConfirmDialog guards={[guard("a", "check CI"), guard("b", "pull")]} onCancel={vi.fn()} onConfirm={vi.fn()} />);
    const list = screen.getByTestId("stopped-schedules");
    expect(within(list).getAllByRole("listitem")).toHaveLength(2);
    expect(list).toHaveTextContent("check CI");
    expect(list).toHaveTextContent("resume if you reopen it");
    expect(screen.queryByText("The following will be lost if you continue.")).not.toBeInTheDocument();
  });
});
