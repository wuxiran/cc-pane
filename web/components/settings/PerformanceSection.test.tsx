import "@/i18n";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { TerminalSettings } from "@/types";
import { DEFAULT_PERFORMANCE_SETTINGS, PERFORMANCE_LIMITS, type PerformanceSettings } from "@/types";
import PerformanceSection from "./PerformanceSection";
import { invokeIfTauri } from "@/services/runtime";
import { toastOk, toastWarn } from "@/lib/feedback";

vi.mock("@/services/runtime", () => ({
  invokeIfTauri: vi.fn(),
  isTauriRuntime: () => false,
}));

vi.mock("@/lib/feedback", () => ({
  toastOk: vi.fn(),
  toastWarn: vi.fn(),
}));

const mockInvoke = vi.mocked(invokeIfTauri);

function createValue(overrides: Partial<PerformanceSettings> = {}): PerformanceSettings {
  return { ...DEFAULT_PERFORMANCE_SETTINGS, ...overrides };
}

function createTerminal(overrides: Partial<TerminalSettings> = {}): TerminalSettings {
  return {
    fontSize: 15,
    fontFamily: "Consolas",
    cursorStyle: "block",
    cursorBlink: true,
    scrollback: 5000,
    themeMode: "followApp",
    rendererMode: "auto",
    showContextUsage: true,
    showStatusBar: true,
    taskQueueEnabled: true,
    pathLinksEnabled: true,
    shell: null,
    disableConptySanitize: null,
    resumeIdBackfillEnabled: null,
    daemonEnabled: false,
    daemonOrphanTtlMinutes: 1440,
    daemonOrphanReaperDisabled: false,
    snapshotApplyKillEnabled: false,
    autoAdoptDaemonSessions: false,
    lowerSessionPriority: true,
    keepAwakeWhileWorking: true,
    sessionCpuWeight: null,
    splitShortcutPassthrough: false,
    inlineImagesEnabled: false,
    ...overrides,
  };
}

/** shadcn Slider 的 role="slider" 在 Thumb 上，aria-label 不透传，按根节点 id 定位。 */
function cpuWeightThumb(root: ParentNode): HTMLElement {
  const thumb = root.querySelector('#terminal-session-cpu-weight [role="slider"]');
  if (!(thumb instanceof HTMLElement)) throw new Error("cpu weight slider thumb not rendered");
  return thumb;
}

/** 「高级」折叠区的展开按钮（标题 + 说明共同组成可访问名）。 */
function advancedToggle(): HTMLElement {
  return screen.getByRole("button", { name: /^(高级|Advanced)/ });
}

/** 默认展开「高级」，让下面逐 id 的用例能拿到折叠区里的控件；需要验证折叠态时传 openAdvanced: false。 */
function renderSection(props: {
  value?: PerformanceSettings;
  terminal?: TerminalSettings;
  openAdvanced?: boolean;
} = {}) {
  const onChange = vi.fn<(next: PerformanceSettings) => void>();
  const onTerminalChange = vi.fn<(next: TerminalSettings) => void>();
  const utils = render(
    <PerformanceSection
      value={props.value ?? createValue()}
      onChange={onChange}
      terminal={props.terminal ?? createTerminal()}
      onTerminalChange={onTerminalChange}
    />,
  );
  if (props.openAdvanced !== false) fireEvent.click(advancedToggle());
  return { ...utils, onChange, onTerminalChange };
}

const SWITCH_IDS: Array<[string, keyof PerformanceSettings]> = [
  ["performance-build-parallelism-enabled", "buildParallelismEnabled"],
  ["performance-codex-lightweight-enabled", "codexLightweightEnabled"],
  ["performance-codex-low-spec-mode", "codexLowSpecMode"],
  ["performance-heavy-gate-enabled", "heavyGateEnabled"],
  ["performance-heavy-ledger-enabled", "heavyLedgerEnabled"],
  ["performance-wsl-quota-enabled", "wslQuotaEnabled"],
];

const NUMBER_IDS: Array<[string, keyof PerformanceSettings]> = [
  ["performance-build-jobs", "buildJobs"],
  ["performance-rg-threads", "rgThreads"],
  ["performance-heavy-gate-slots", "heavyGateSlots"],
  ["performance-heavy-gate-timeout-secs", "heavyGateTimeoutSecs"],
  ["performance-wsl-cpu-weight", "wslCpuWeight"],
  ["performance-wsl-memory-high-percent", "wslMemoryHighPercent"],
  ["performance-parked-terminal-limit", "parkedTerminalLimit"],
  ["performance-park-delay-secs", "parkDelaySecs"],
];

describe("PerformanceSection", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("shows only everyday controls and keeps advanced tuning collapsed by default", () => {
    const { container } = renderSection({ openAdvanced: false });
    const toggle = advancedToggle();
    expect(toggle).toHaveAttribute("aria-expanded", "false");

    // 常用项默认可见
    expect(container.querySelector("#performance-build-parallelism-enabled")).not.toBeNull();
    expect(container.querySelector("#performance-build-jobs")).not.toBeNull();
    expect(container.querySelector("#terminal-lower-session-priority")).not.toBeNull();
    expect(container.querySelector("#terminal-keep-awake-while-working")).not.toBeNull();
    expect(container.querySelector("#terminal-session-cpu-weight")).not.toBeNull();

    // 门禁 / 台账 / 停泊 / WSL 配额 / Codex 轻量默认收起
    const advancedIds = [
      "performance-heavy-gate-enabled",
      "performance-heavy-ledger-enabled",
      "performance-parked-terminal-limit",
      "performance-wsl-quota-enabled",
      "performance-codex-lightweight-enabled",
    ];
    for (const id of advancedIds) expect(container.querySelector(`#${id}`), id).toBeNull();
    expect(screen.queryByRole("button", { name: /清空记录|Clear log/i })).toBeNull();

    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    for (const id of advancedIds) expect(container.querySelector(`#${id}`), id).not.toBeNull();
  });

  it("keeps raw config keys and version numbers out of control labels", () => {
    const { container } = renderSection();
    const labels = [...container.querySelectorAll("label")].map((label) => label.textContent ?? "").join("\n");
    expect(labels).not.toMatch(/CARGO_BUILD_JOBS|tui\.|agents\.max_concurrent|cc-panes-ctl|CPUWeight|MemoryHigh/);
    expect(container.textContent).not.toMatch(/0\.12\.21/);
  });

  // 各控件的存在性由下方逐 id 的 emit 用例覆盖；这里只断言它们覆盖不到的初始状态
  it("bounds the cpu weight slider to 1-9 and ships the heavy gate off by default", () => {
    const { container } = renderSection();
    expect(cpuWeightThumb(container)).toHaveAttribute("aria-valuemin", "1");
    expect(cpuWeightThumb(container)).toHaveAttribute("aria-valuemax", "9");
    expect(container.querySelector("#performance-heavy-gate-enabled")).toHaveAttribute("aria-checked", "false");
  });

  it("emits every switch under its own key", async () => {
    const user = userEvent.setup();
    for (const [id, key] of SWITCH_IDS) {
      const value = createValue();
      const { container, onChange, unmount } = renderSection({ value });
      await user.click(container.querySelector(`#${id}`)!);
      expect(onChange, key).toHaveBeenLastCalledWith({ ...value, [key]: !value[key] });
      unmount();
    }
  });

  it("emits every number field under its own key as a number", () => {
    for (const [id, key] of NUMBER_IDS) {
      const value = createValue({ buildParallelismEnabled: true, heavyGateEnabled: true, wslQuotaEnabled: true });
      const { container, onChange, unmount } = renderSection({ value });
      fireEvent.change(container.querySelector(`#${id}`)!, { target: { value: "7" } });
      expect(onChange, key).toHaveBeenLastCalledWith({ ...value, [key]: 7 });
      unmount();
    }
  });

  it("clamps required numbers into PERFORMANCE_LIMITS on blur and falls back when empty", () => {
    const value = createValue({ parkedTerminalLimit: 99, parkDelaySecs: 1 });
    const { container, onChange } = renderSection({ value });

    fireEvent.blur(container.querySelector("#performance-parked-terminal-limit")!, { target: { value: "99" } });
    expect(onChange).toHaveBeenLastCalledWith(
      expect.objectContaining({ parkedTerminalLimit: PERFORMANCE_LIMITS.parkedTerminalLimit.max }),
    );

    fireEvent.blur(container.querySelector("#performance-park-delay-secs")!, { target: { value: "1" } });
    expect(onChange).toHaveBeenLastCalledWith(
      expect.objectContaining({ parkDelaySecs: PERFORMANCE_LIMITS.parkDelaySecs.min }),
    );

    fireEvent.blur(container.querySelector("#performance-heavy-gate-timeout-secs")!, { target: { value: "" } });
    expect(onChange).toHaveBeenLastCalledWith(
      expect.objectContaining({ heavyGateTimeoutSecs: DEFAULT_PERFORMANCE_SETTINGS.heavyGateTimeoutSecs }),
    );
  });

  it("keeps an empty draft while typing instead of committing 0, then falls back on blur", () => {
    // 起始值刻意不等于默认值：失焦回落 (300) 才会与现值 (120) 不同而被提交
    const value = createValue({ heavyGateEnabled: true, heavyGateTimeoutSecs: 120 });
    const { container, onChange } = renderSection({ value });
    const input = container.querySelector<HTMLInputElement>("#performance-heavy-gate-timeout-secs")!;

    // 清空准备重打：不提交（以前这里会提交 Number("") === 0，再被钳成 10）
    fireEvent.change(input, { target: { value: "" } });
    expect(onChange).not.toHaveBeenCalled();
    expect(input.value).toBe("");

    // 清空后失焦：回落到默认值，不是 0 也不是钳位下限；草稿丢弃、回显外部值
    fireEvent.blur(input, { target: { value: "" } });
    expect(onChange).toHaveBeenLastCalledWith({
      ...value,
      heavyGateTimeoutSecs: DEFAULT_PERFORMANCE_SETTINGS.heavyGateTimeoutSecs,
    });
    // （jsdom 对受控 number input 的 .value 回写不可靠，这里只断言提交行为）

    // 打合法数字：即时透传
    fireEvent.change(input, { target: { value: "45" } });
    expect(onChange).toHaveBeenLastCalledWith({ ...value, heavyGateTimeoutSecs: 45 });

    expect(onChange.mock.calls.flat().some((next) => next.heavyGateTimeoutSecs === 0)).toBe(false);
  });

  it("ships WSL MemoryHigh default 0 (unset) and caps it at 90", () => {
    expect(DEFAULT_PERFORMANCE_SETTINGS.wslMemoryHighPercent).toBe(0);
    expect(PERFORMANCE_LIMITS.wslMemoryHighPercent).toEqual({ min: 0, max: 90 });
    const { container, onChange } = renderSection({ value: createValue({ wslMemoryHighPercent: 95 }) });
    fireEvent.blur(container.querySelector("#performance-wsl-memory-high-percent")!, { target: { value: "95" } });
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ wslMemoryHighPercent: 90 }));
  });

  it("does not emit on blur when the value is already within limits", () => {
    const { container, onChange } = renderSection({ value: createValue({ parkDelaySecs: 30 }) });
    fireEvent.blur(container.querySelector("#performance-park-delay-secs")!, { target: { value: "30" } });
    expect(onChange).not.toHaveBeenCalled();
  });

  it("treats an empty nullable number as auto (null) and clamps non-empty values on blur", () => {
    const value = createValue({ buildJobs: 16 });
    const { container, onChange } = renderSection({ value });
    const input = container.querySelector("#performance-build-jobs")!;

    fireEvent.change(input, { target: { value: "" } });
    expect(onChange).toHaveBeenLastCalledWith({ ...value, buildJobs: null });

    fireEvent.blur(input, { target: { value: "9999" } });
    expect(onChange).toHaveBeenLastCalledWith({ ...value, buildJobs: PERFORMANCE_LIMITS.buildJobs.max });

    fireEvent.blur(input, { target: { value: "0" } });
    expect(onChange).toHaveBeenLastCalledWith({ ...value, buildJobs: PERFORMANCE_LIMITS.buildJobs.min });
  });

  it("disables dependent inputs when their group switch is off", () => {
    const { container } = renderSection({
      value: createValue({ buildParallelismEnabled: false, heavyGateEnabled: false, wslQuotaEnabled: false }),
    });
    expect(container.querySelector("#performance-build-jobs")).toBeDisabled();
    expect(container.querySelector("#performance-heavy-gate-slots")).toBeDisabled();
    expect(container.querySelector("#performance-heavy-gate-timeout-secs")).toBeDisabled();
    expect(container.querySelector("#performance-wsl-cpu-weight")).toBeDisabled();
    expect(container.querySelector("#performance-parked-terminal-limit")).not.toBeDisabled();
  });

  it("moves the lowerSessionPriority switch here and keeps it under settings.terminal", async () => {
    const user = userEvent.setup();
    const terminal = createTerminal({ lowerSessionPriority: true });
    const { onChange, onTerminalChange } = renderSection({ terminal });

    const toggle = screen.getByRole("switch", { name: /降低会话优先级|Lower session priority/i });
    expect(toggle).toBeChecked();
    await user.click(toggle);

    expect(onTerminalChange).toHaveBeenLastCalledWith({ ...terminal, lowerSessionPriority: false });
    expect(onChange).not.toHaveBeenCalled();
  });

  it("toggles keepAwakeWhileWorking under settings.terminal (default on)", async () => {
    const user = userEvent.setup();
    const terminal = createTerminal({ keepAwakeWhileWorking: true });
    const { onChange, onTerminalChange } = renderSection({ terminal });

    const toggle = screen.getByRole("switch", { name: /AI 工作时不让电脑休眠|Keep the computer awake while AI works/i });
    expect(toggle).toBeChecked();
    await user.click(toggle);

    expect(onTerminalChange).toHaveBeenLastCalledWith({ ...terminal, keepAwakeWhileWorking: false });
    expect(onChange).not.toHaveBeenCalled();
  });

  it("maps the cpu weight slider to settings.terminal.sessionCpuWeight with 5 stored as null", async () => {
    const user = userEvent.setup();
    const terminal = createTerminal({ sessionCpuWeight: null });
    const first = renderSection({ terminal });

    const slider = cpuWeightThumb(first.container);
    expect(slider).toHaveAttribute("aria-valuenow", "5");
    slider.focus();
    await user.keyboard("{ArrowLeft}");
    expect(first.onTerminalChange).toHaveBeenLastCalledWith({ ...terminal, sessionCpuWeight: 4 });
    expect(first.onChange).not.toHaveBeenCalled();
    first.unmount();

    // 从 4 回到中性 5 → 存 null
    const weighted = createTerminal({ sessionCpuWeight: 4 });
    const second = renderSection({ terminal: weighted });
    const back = cpuWeightThumb(second.container);
    expect(back).toHaveAttribute("aria-valuenow", "4");
    back.focus();
    await user.keyboard("{ArrowRight}");
    expect(second.onTerminalChange).toHaveBeenLastCalledWith({ ...weighted, sessionCpuWeight: null });
  });

  it("clears the ledger through the tauri command and toasts on success", async () => {
    mockInvoke.mockResolvedValue(3);
    const user = userEvent.setup();
    renderSection();

    await user.click(screen.getByRole("button", { name: /清空记录|Clear log/i }));

    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("clear_heavy_commands"));
    await waitFor(() => expect(toastOk).toHaveBeenCalled());
    expect(toastWarn).not.toHaveBeenCalled();
  });

  it("degrades to a warning toast when the ledger command is missing or fails", async () => {
    const user = userEvent.setup();

    mockInvoke.mockResolvedValue(undefined);
    const first = renderSection();
    await user.click(screen.getByRole("button", { name: /清空记录|Clear log/i }));
    await waitFor(() => expect(toastWarn).toHaveBeenCalledTimes(1));
    first.unmount();

    mockInvoke.mockRejectedValue(new Error("command clear_heavy_commands not found"));
    renderSection();
    await user.click(screen.getByRole("button", { name: /清空记录|Clear log/i }));
    await waitFor(() => expect(toastWarn).toHaveBeenCalledTimes(2));
    expect(toastOk).not.toHaveBeenCalled();
  });
});
