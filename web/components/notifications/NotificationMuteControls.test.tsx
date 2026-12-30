import i18n from "@/i18n";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { MutedBanner, MuteDurationPicker, useActiveMute } from "./NotificationMuteControls";

beforeEach(async () => { await i18n.changeLanguage("zh-CN"); });
afterEach(() => { vi.useRealTimers(); });

it("自定义分钟数：非法值不能提交，合法值换算成截止时间", async () => {
  const onMute = vi.fn(async (_until: number) => {});
  render(<MuteDurationPicker onMute={onMute} />);
  const input = screen.getByRole("spinbutton", { name: "自定义静音分钟数" });
  const apply = screen.getByRole("button", { name: "开始静音" });
  for (const bad of ["", "0", "1.5", "10081"]) {
    fireEvent.change(input, { target: { value: bad } });
    expect(apply).toBeDisabled();
  }
  fireEvent.change(input, { target: { value: "45" } });
  const before = Date.now();
  fireEvent.click(apply);
  await waitFor(() => expect(onMute).toHaveBeenCalledTimes(1));
  expect(onMute.mock.calls[0][0] - before).toBeGreaterThanOrEqual(45 * 60_000);
  expect(onMute.mock.calls[0][0] - before).toBeLessThan(46 * 60_000);
});

it("静音失败时显示原因", async () => {
  render(<MuteDurationPicker onMute={async () => { throw new Error("disk full"); }} />);
  fireEvent.click(screen.getByRole("button", { name: "1 小时" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("disk full");
});

it("状态条可以提前恢复；永久暂停不显示时间", () => {
  const onResume = vi.fn(async () => {});
  const { rerender } = render(<MutedBanner until={Date.now() + 60_000} onResume={onResume} />);
  expect(screen.getByText(/^已静音，.+ 恢复$/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "恢复提醒" }));
  expect(onResume).toHaveBeenCalled();
  // 后端的 u64::MAX 到了 JS 里是个超出日期范围的大数
  rerender(<MutedBanner until={18446744073709551615} onResume={onResume} />);
  expect(screen.getByText("已静音，直到手动恢复")).toBeInTheDocument();
});

it("到点后自动回到未静音", () => {
  vi.useFakeTimers();
  function Probe({ until }: { until: number }) {
    return <p>{useActiveMute(until) === null ? "off" : "on"}</p>;
  }
  render(<Probe until={Date.now() + 60_000} />);
  expect(screen.getByText("on")).toBeInTheDocument();
  act(() => { vi.advanceTimersByTime(61_000); });
  expect(screen.getByText("off")).toBeInTheDocument();
});
