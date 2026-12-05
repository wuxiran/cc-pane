import { describe, expect, it } from "vitest";
import fixture from "./__fixtures__/legacy-import.json";
import { addEpisode, appendShots, moveShot, NewerSchemaError, removeEpisode, removeShots, updateEpisode, updateShot } from "./model";
import { DramaStore, INDEX_KEY, LEGACY_KEY, META_KEY, memoryData, projectKey } from "./store";
import { SCHEMA_VERSION } from "./types";

describe("DramaStore 项目", () => {
  it("按工作空间列出项目，新建写索引和空文档，删除两处都清", async () => {
    const data = memoryData();
    const store = new DramaStore(data);
    const a = await store.createProject("ws-a", "短剧 1");
    await store.createProject("ws-b", "别的空间");
    expect((await store.listProjects("ws-a")).map((p) => p.title)).toEqual(["短剧 1"]);
    expect(data.docs.get(INDEX_KEY)).toMatchObject({ schemaVersion: SCHEMA_VERSION });
    expect(data.docs.get(projectKey(a.id))).toEqual({ schemaVersion: SCHEMA_VERSION, projectId: a.id, episodes: [] });

    const renamed = await store.updateProject(a.id, { title: "改名" });
    expect(renamed.title).toBe("改名");
    expect((await store.listProjects("ws-a"))[0].title).toBe("改名");

    await store.deleteProject(a.id);
    expect(await store.listProjects("ws-a")).toEqual([]);
    expect(data.docs.has(projectKey(a.id))).toBe(false);
  });

  it("并发写排队，不丢更新", async () => {
    const store = new DramaStore(memoryData());
    await Promise.all([1, 2, 3, 4].map((n) => store.createProject("ws", `P${n}`)));
    expect(await store.listProjects("ws")).toHaveLength(4);
  });

  it("文档格式比插件新时拒绝读写", async () => {
    const store = new DramaStore(memoryData({ [INDEX_KEY]: { schemaVersion: SCHEMA_VERSION + 1, projects: [] } }));
    await expect(store.loadIndex()).rejects.toBeInstanceOf(NewerSchemaError);
    await expect(store.createProject("ws", "x")).rejects.toBeInstanceOf(NewerSchemaError);
  });
});

describe("DramaStore 分集与镜头", () => {
  it("分集增改删、镜头追加 / 修改 / 排序 / 批量删除都落盘", async () => {
    const data = memoryData();
    const store = new DramaStore(data);
    const project = await store.createProject("ws", "P");

    let episodeId = "";
    await store.mutateProject(project.id, (doc) => {
      const result = addEpisode(doc, "第 1 集");
      episodeId = result.episode.id;
      return result.doc;
    });
    await store.mutateProject(project.id, (doc) => updateEpisode(doc, episodeId, { screenplay: "剧本" }));
    let doc = await store.mutateProject(project.id, (d) =>
      appendShots(d, episodeId, [{ title: "A" }, { title: "B" }, { title: "C", prompt: "p" }]),
    );
    const [a, b, c] = doc.episodes[0].shots;
    expect([a.ordinal, b.ordinal, c.ordinal]).toEqual([0, 1, 2]);
    expect(c).toMatchObject({ prompt: "p", dialogue: "", imageNodeId: null });

    doc = await store.mutateProject(project.id, (d) => moveShot(d, episodeId, c.id, -1));
    expect(doc.episodes[0].shots.map((s) => s.title)).toEqual(["A", "C", "B"]);
    // 越界不动
    expect(moveShot(doc, episodeId, a.id, -1)).toBe(doc);

    doc = await store.mutateProject(project.id, (d) => updateShot(d, episodeId, b.id, { dialogue: "台词" }));
    expect(doc.episodes[0].shots[2]).toMatchObject({ title: "B", dialogue: "台词" });

    doc = await store.mutateProject(project.id, (d) => removeShots(d, episodeId, [a.id, b.id]));
    expect(doc.episodes[0].shots.map((s) => [s.title, s.ordinal])).toEqual([["C", 0]]);

    const reloaded = await store.loadProject(project.id);
    expect(reloaded.episodes[0]).toMatchObject({ title: "第 1 集", screenplay: "剧本" });
    expect(reloaded.episodes[0].shots).toHaveLength(1);

    await store.mutateProject(project.id, (d) => removeEpisode(d, episodeId));
    expect((await store.loadProject(project.id)).episodes).toEqual([]);
  });

  it("改不存在的分集时报错且不写", async () => {
    const data = memoryData();
    const store = new DramaStore(data);
    const project = await store.createProject("ws", "P");
    const before = data.docs.get(projectKey(project.id));
    await expect(store.mutateProject(project.id, (d) => updateEpisode(d, "nope", { title: "x" }))).rejects.toThrow(/not found/);
    expect(data.docs.get(projectKey(project.id))).toEqual(before);
  });
});

describe("DramaStore 旧数据导入", () => {
  it("没有数据且有 legacy-import 时导入一次，保留原文件并记标记", async () => {
    const data = memoryData({ [LEGACY_KEY]: fixture });
    const store = new DramaStore(data);
    expect(await store.importLegacyIfNeeded()).toEqual({ projects: 2, episodes: 3, shots: 3 });
    expect(data.docs.has(LEGACY_KEY)).toBe(true);
    expect(data.docs.get(META_KEY)).toMatchObject({ schemaVersion: SCHEMA_VERSION, legacyImport: { projects: 2 } });

    const projects = await store.listProjects("ws-a");
    expect(projects.map((p) => p.title)).toEqual(["都市夜行"]);
    const doc = await store.loadProject(projects[0].id);
    expect(doc.episodes[0].shots.map((s) => s.title)).toEqual(["开场", "对峙"]);

    // 再跑一次什么都不做（用户改过的数据不会被覆盖）
    await store.updateProject(projects[0].id, { title: "改过" });
    expect(await store.importLegacyIfNeeded()).toBeNull();
    expect((await store.listProjects("ws-a"))[0].title).toBe("改过");
  });

  it("已有自己的数据时不导；没有 legacy 文件时不导", async () => {
    const withData = memoryData({ [LEGACY_KEY]: fixture, [INDEX_KEY]: { schemaVersion: 1, projects: [] } });
    expect(await new DramaStore(withData).importLegacyIfNeeded()).toBeNull();
    expect(withData.docs.has(META_KEY)).toBe(false);

    const empty = memoryData();
    expect(await new DramaStore(empty).importLegacyIfNeeded()).toBeNull();
    expect(empty.docs.size).toBe(0);
  });

  it("中途失败后下次启动重新导入", async () => {
    const data = memoryData({ [LEGACY_KEY]: fixture });
    let failIndex = true;
    const flaky = {
      ...data,
      async set(key: string, value: unknown) {
        if (key === INDEX_KEY && failIndex) throw new Error("disk full");
        return data.set(key, value);
      },
    };
    await expect(new DramaStore(flaky).importLegacyIfNeeded()).rejects.toThrow("disk full");
    failIndex = false;
    expect(await new DramaStore(flaky).importLegacyIfNeeded()).toEqual({ projects: 2, episodes: 3, shots: 3 });
  });
});
