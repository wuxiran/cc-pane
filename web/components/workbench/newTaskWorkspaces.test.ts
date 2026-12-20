import { describe, expect, it } from "vitest";
import { applyNewTaskEnv, envIncomplete, INHERIT_ENV, type NewTaskLaunch } from "./newTaskWorkspaces";

const bound: NewTaskLaunch = {
  path: "/ws",
  workspaceName: "ws",
  providerId: "bound-provider",
  providerAccountId: "bound-account",
  launchProfileId: "bound-profile",
};

describe("applyNewTaskEnv", () => {
  it("跟随绑定：保留工作空间绑定的供应商、账号和启动档", () => {
    expect(applyNewTaskEnv(bound, INHERIT_ENV)).toEqual({ ...bound, providerSelection: "inherit" });
  });

  it("指定供应商：换成选的供应商和账号，启动档选了就覆盖", () => {
    expect(applyNewTaskEnv(bound, { providerSelection: "explicit", providerId: "p2", providerAccountId: "a2", launchProfileId: "lp" }))
      .toEqual(expect.objectContaining({ providerSelection: "explicit", providerId: "p2", providerAccountId: "a2", launchProfileId: "lp", path: "/ws" }));
  });

  it("指定供应商但没选账号：用该供应商默认账号，不沿用绑定的账号", () => {
    expect(applyNewTaskEnv(bound, { providerSelection: "explicit", providerId: "p2" }).providerAccountId).toBeUndefined();
  });

  it("不用供应商：清掉供应商和账号", () => {
    const next = applyNewTaskEnv(bound, { providerSelection: "none" });
    expect(next.providerId).toBeUndefined();
    expect(next.providerAccountId).toBeUndefined();
    expect(next.launchProfileId).toBe("bound-profile");
  });

  it("不改原对象", () => {
    applyNewTaskEnv(bound, { providerSelection: "none" });
    expect(bound.providerId).toBe("bound-provider");
  });
});

describe("envIncomplete", () => {
  it("只有「指定供应商」却没选具体供应商时不完整", () => {
    expect(envIncomplete({ providerSelection: "explicit" })).toBe(true);
    expect(envIncomplete({ providerSelection: "explicit", providerId: "p" })).toBe(false);
    expect(envIncomplete(INHERIT_ENV)).toBe(false);
    expect(envIncomplete({ providerSelection: "none" })).toBe(false);
  });
});
