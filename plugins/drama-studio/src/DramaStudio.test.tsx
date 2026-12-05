// 用假宿主渲染整页：旧数据导入 → 按工作空间列项目 → 新建剧集 → AI 拆分镜 → 排序 / 批量删除。
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PluginHost, PluginViewSpec, PluginWorkspacesSnapshot } from "../../types/host";
import fixture from "./__fixtures__/legacy-import.json";
import { activate } from "./index";
import { LEGACY_KEY, memoryData } from "./store";

function fakeHost(options: { reply?: string; workspaces?: PluginWorkspacesSnapshot } = {}) {
  const data = memoryData({ [LEGACY_KEY]: fixture });
  const prefs = new Map<string, unknown>();
  const views: PluginViewSpec[] = [];
  const host = {
    id: "drama-studio",
    lang: () => "zh",
    useLang: () => "zh",
    notify: vi.fn(),
    data,
    storage: {
      use: (key: string, fallback: unknown) => prefs.get(key) ?? fallback,
      set: (key: string, value: unknown) => prefs.set(key, value),
    },
    llm: {
      providers: vi.fn(async () => [{ id: "p1", name: "GPT", defaultModelId: "m", models: [] }]),
      complete: vi.fn(async () => options.reply ?? "[]"),
    },
    workspaces: {
      use: () =>
        options.workspaces ?? {
          currentId: "ws-a",
          workspaces: [{ id: "ws-a", name: "A", alias: null, path: null, projects: [] }],
        },
    },
    register: (_slot: string, spec: PluginViewSpec) => {
      views.push(spec);
      return () => {};
    },
  };
  return { host: host as unknown as PluginHost & typeof host, views, data };
}

async function mount(options?: Parameters<typeof fakeHost>[0]) {
  const env = fakeHost(options);
  activate(env.host);
  expect(env.views[0]).toMatchObject({ id: "main", icon: "Clapperboard" });
  const View = env.views[0].component;
  render(<View />);
  await act(async () => {});
  return env;
}

const flush = () => act(async () => {});

afterEach(cleanup);

describe("DramaStudio 插件页", () => {
  it("导入旧数据并只列当前工作空间的项目", async () => {
    const { host } = await mount();
    expect(host.notify).toHaveBeenCalledWith(expect.stringContaining("已导入旧版短剧数据"), "success");
    expect(screen.getByText("都市夜行")).toBeTruthy();
    expect(screen.queryByText("山海志")).toBeNull();
    expect(screen.getByText(/EP1 · 序章/)).toBeTruthy();
    expect((screen.getByTestId("drama-screenplay") as HTMLTextAreaElement).value).toBe("第一场……");
    expect(screen.getByTestId("drama-shot-s1")).toBeTruthy();
  });

  it("没有工作空间时提示先选择", async () => {
    await mount({ workspaces: { currentId: null, workspaces: [] } });
    expect(screen.getByText("请先选择工作空间。")).toBeTruthy();
  });

  it("AI 拆分把镜头追加到本集并落盘", async () => {
    const reply = 'ok [{"title":"新镜头","dialogue":"","prompt":"p"}]';
    const { host, data } = await mount({ reply });
    await act(async () => fireEvent.click(screen.getByTestId("drama-split-shots")));
    await flush();
    expect(host.llm.complete).toHaveBeenCalledWith(expect.objectContaining({ providerId: "p1", prompt: "第一场……", maxTokens: 4096 }));
    expect(screen.getByDisplayValue("新镜头")).toBeTruthy();
    const doc = data.docs.get("project-8f0c2c1e-0000-4000-8000-000000000001") as { episodes: Array<{ shots: unknown[] }> };
    expect(doc.episodes[0].shots).toHaveLength(3);
  });

  it("下移镜头、勾选后批量删除（需确认）", async () => {
    await mount();
    const first = screen.getByTestId("drama-shot-s1");
    await act(async () => fireEvent.click(within(first).getByLabelText("下移")));
    await flush();
    const order = () => screen.getAllByTestId(/^drama-shot-/).map((el) => el.dataset.testid);
    expect(order()).toEqual(["drama-shot-s2", "drama-shot-s1"]);

    fireEvent.click(screen.getByLabelText("全选", { selector: "input" }));
    await act(async () => fireEvent.click(screen.getByTestId("drama-delete-selected")));
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "确定" })));
    await flush();
    expect(screen.queryAllByTestId(/^drama-shot-/)).toHaveLength(0);
  });

  it("新建短剧与剧集", async () => {
    await mount();
    await act(async () => fireEvent.click(screen.getByLabelText("新建短剧")));
    await flush();
    expect(screen.getByText("短剧 2")).toBeTruthy();
    await act(async () => fireEvent.click(screen.getByLabelText("新建剧集")));
    await flush();
    expect(screen.getByText(/EP1 · 第 1 集/)).toBeTruthy();
  });
});
