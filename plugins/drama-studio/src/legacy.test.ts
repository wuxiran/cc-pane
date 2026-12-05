import { describe, expect, it } from "vitest";
import fixture from "./__fixtures__/legacy-import.json";
import { mapLegacyImport } from "./legacy";
import { isSafeId } from "./model";
import { SCHEMA_VERSION } from "./types";

describe("mapLegacyImport", () => {
  const mapping = mapLegacyImport(fixture);

  it("snake_case 列映射成项目索引，保留 workspace 与时间", () => {
    expect(mapping.index.schemaVersion).toBe(SCHEMA_VERSION);
    expect(mapping.index.projects[0]).toEqual({
      id: "8f0c2c1e-0000-4000-8000-000000000001",
      workspaceId: "ws-a",
      title: "都市夜行",
      description: "悬疑",
      createdAt: "2026-05-01T10:00:00Z",
      updatedAt: "2026-05-03T10:00:00Z",
    });
  });

  it("不能做 data key 的项目 id 换成新 id，分集仍挂在它下面", () => {
    const second = mapping.index.projects[1];
    expect(second.title).toBe("山海志");
    expect(second.id).not.toBe("p/2 bad id");
    expect(isSafeId(second.id)).toBe(true);
    const doc = mapping.docs.find((d) => d.projectId === second.id)!;
    expect(doc.episodes.map((e) => e.title)).toEqual(["山门"]);
    // 空串的媒体引用规整为 null，非空的原样保留
    expect(doc.episodes[0].shots[0]).toMatchObject({ videoNodeId: "vnode", videoRunId: null });
  });

  it("分集、镜头按 ordinal 排好，媒体引用作为普通数据保留", () => {
    const doc = mapping.docs[0];
    expect(doc.schemaVersion).toBe(SCHEMA_VERSION);
    expect(doc.episodes.map((e) => e.id)).toEqual(["e1", "e2"]);
    expect(doc.episodes[0]).toMatchObject({ title: "序章", screenplay: "第一场……", ordinal: 0 });
    expect(doc.episodes[0].shots.map((s) => s.id)).toEqual(["s1", "s2"]);
    expect(doc.episodes[0].shots[1]).toMatchObject({
      title: "对峙",
      dialogue: "站住！",
      prompt: "two men in rain",
      imageNodeId: "node-9",
      imageRunId: "run-9",
      videoNodeId: null,
    });
    expect(doc.episodes[1].shots).toEqual([]);
  });

  it("计数与孤儿行", () => {
    expect(mapping.counts).toEqual({ projects: 2, episodes: 3, shots: 3 });
    expect(mapping.orphans).toEqual({ episodes: 1, shots: 1 });
  });

  it("空或畸形输入得到空结果", () => {
    expect(mapLegacyImport(null).counts).toEqual({ projects: 0, episodes: 0, shots: 0 });
    expect(mapLegacyImport({ projects: "x", episodes: [1, null] }).docs).toEqual([]);
  });
});
