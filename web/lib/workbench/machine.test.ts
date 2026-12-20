import { describe, expect, it } from "vitest";
import { LOCAL_MACHINE, machineOf, machineOfPath, projectLaunch } from "./machine";

describe("machine · 从路径认机器", () => {
  it("本机路径", () => {
    expect(machineOfPath("/repo/app")).toEqual(LOCAL_MACHINE);
    expect(machineOfPath("C:\\work\\app")).toEqual(LOCAL_MACHINE);
  });

  it("WSL UNC 路径和启动链的键一致", () => {
    expect(machineOfPath("\\\\wsl.localhost\\Ubuntu\\home\\me")).toEqual(
      machineOf({ wsl: { remotePath: "/home/me", distro: "Ubuntu" } }),
    );
    expect(machineOfPath("\\\\wsl$\\Debian\\srv").key).toBe("wsl:Debian");
  });

  it("ssh:// 路径：对得上已保存的机器就用 machineId，否则退回 user@host:port", () => {
    const lookup = (host: string, port: number, user?: string) =>
      host === "build-box" && port === 2222 && user === "dev" ? "m-1" : undefined;
    expect(machineOfPath("ssh://dev@build-box:2222/srv/api", lookup)).toEqual({
      key: "ssh:m-1",
      kind: "ssh",
      label: "dev@build-box:2222",
    });
    expect(machineOfPath("ssh://build-box/srv/web", lookup)).toEqual({ key: "ssh:build-box:22", kind: "ssh", label: "build-box" });
    expect(machineOfPath("ssh://dev@build-box/srv").key).toBe("ssh:dev@build-box:22");
  });
});

describe("machine · 登记的项目", () => {
  it("WSL 项目用工作空间的发行版；SSH 项目用自己的连接", () => {
    expect(projectLaunch({ wsl: { distro: "Ubuntu" } as never }, { wslRemotePath: "/home/me/x" })).toEqual({
      ssh: undefined,
      wsl: { remotePath: "/home/me/x", distro: "Ubuntu" },
    });
    const ssh = { host: "h", port: 22, remotePath: "/x", machineId: "m-2" };
    expect(machineOf(projectLaunch({}, { ssh })).key).toBe("ssh:m-2");
    expect(projectLaunch({}, {})).toEqual({ ssh: undefined, wsl: undefined });
  });
});
