import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./runtime", () => ({ invokeIfTauri: vi.fn() }));

import { invokeIfTauri } from "./runtime";
import { redactGatewayService } from "./redactGatewayService";

const invoke = vi.mocked(invokeIfTauri);

describe("redactGatewayService.getSessionRouteStatus", () => {
  beforeEach(() => invoke.mockReset());

  it("透传后端三态", async () => {
    invoke.mockResolvedValueOnce({ status: "notRouted" });
    await expect(redactGatewayService.getSessionRouteStatus("s")).resolves.toEqual({ status: "notRouted" });
    const stats = { distinct: 1, byKind: {}, replacements: 1, requests: 1, passthrough: 0 };
    invoke.mockResolvedValueOnce({ status: "routed", stats });
    await expect(redactGatewayService.getSessionRouteStatus("s")).resolves.toEqual({ status: "routed", stats });
  });

  it("读取失败、非桌面端、旧形状（null / 裸统计）一律 unknown，不当成未路由", async () => {
    invoke.mockRejectedValueOnce(new Error("boom"));
    invoke.mockResolvedValueOnce(undefined);
    invoke.mockResolvedValueOnce(null);
    invoke.mockResolvedValueOnce({ distinct: 1, byKind: {}, replacements: 1, requests: 1, passthrough: 0 });
    for (let i = 0; i < 4; i += 1) {
      await expect(redactGatewayService.getSessionRouteStatus("s")).resolves.toEqual({ status: "unknown" });
    }
  });
});
