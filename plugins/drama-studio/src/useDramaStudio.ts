// 短剧制作台的状态与副作用（移植自内置版 DramaStudio.tsx 的逻辑部分），组件只管渲染。
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { LlmProviderInfo, PluginHost } from "../../types/host";
import type { Translate } from "./i18n";
import {
  addEpisode,
  appendShots,
  moveShot,
  NewerSchemaError,
  removeEpisode,
  removeShots,
  updateEpisode,
  updateShot,
} from "./model";
import { SPLIT_MAX_TOKENS, SPLIT_SYSTEM_PROMPT, parseShotsReply } from "./split";
import type { DramaStore } from "./store";
import type { DramaProject, DramaShot, ProjectDoc, ShotPatch } from "./types";

const PROVIDER_PREF_KEY = "splitProviderId";

export interface DramaStudioDeps {
  host: PluginHost;
  store: DramaStore;
  /** 旧数据导入完成（或失败）后 resolve；首次加载要等它。 */
  ready: Promise<unknown>;
  workspaceId: string | null;
  t: Translate;
}

function messageOf(error: unknown, t: Translate): string {
  if (error instanceof NewerSchemaError) return t("newerSchema", { version: error.version });
  return error instanceof Error ? error.message : String(error);
}

export function useDramaStudio({ host, store, ready, workspaceId, t }: DramaStudioDeps) {
  const [projects, setProjects] = useState<DramaProject[]>([]);
  const [selectedProjectId, setSelectedProjectId] = useState<string | null>(null);
  const [doc, setDoc] = useState<ProjectDoc | null>(null);
  const [selectedEpisodeId, setSelectedEpisodeId] = useState<string | null>(null);
  const [screenplayDraft, setScreenplayDraft] = useState("");
  const [providers, setProviders] = useState<LlmProviderInfo[]>([]);
  const storedProviderId = host.storage.use<string | null>(PROVIDER_PREF_KEY, null);
  const [splitting, setSplitting] = useState(false);
  const [selectedShotIds, setSelectedShotIds] = useState<ReadonlySet<string>>(new Set());
  const docRef = useRef(doc);
  docRef.current = doc;

  const fail = useCallback(
    (key: "loadFailed" | "saveFailed", error: unknown) => host.notify(t(key, { message: messageOf(error, t) }), "error"),
    [host, t],
  );

  const loadProjects = useCallback(async () => {
    if (!workspaceId) {
      setProjects([]);
      setSelectedProjectId(null);
      return;
    }
    try {
      await ready;
      const loaded = await store.listProjects(workspaceId);
      setProjects(loaded);
      setSelectedProjectId((current) => (current && loaded.some((p) => p.id === current) ? current : loaded[0]?.id ?? null));
    } catch (error) {
      fail("loadFailed", error);
    }
  }, [fail, ready, store, workspaceId]);

  useEffect(() => void loadProjects(), [loadProjects]);

  useEffect(() => {
    let cancelled = false;
    if (!selectedProjectId) {
      setDoc(null);
      return;
    }
    store.loadProject(selectedProjectId).then(
      (loaded) => !cancelled && setDoc(loaded),
      (error) => !cancelled && fail("loadFailed", error),
    );
    return () => {
      cancelled = true;
    };
  }, [fail, selectedProjectId, store]);

  const episodes = useMemo(() => doc?.episodes ?? [], [doc]);
  useEffect(() => {
    setSelectedEpisodeId((current) => (current && episodes.some((e) => e.id === current) ? current : episodes[0]?.id ?? null));
  }, [episodes]);

  const selectedEpisode = episodes.find((episode) => episode.id === selectedEpisodeId) ?? null;
  const shots = useMemo(() => selectedEpisode?.shots ?? [], [selectedEpisode]);
  const selectedProject = projects.find((project) => project.id === selectedProjectId) ?? null;

  useEffect(() => setScreenplayDraft(selectedEpisode?.screenplay ?? ""), [selectedEpisode?.id, selectedEpisode?.screenplay]);
  useEffect(() => setSelectedShotIds(new Set()), [selectedEpisodeId]);

  useEffect(() => {
    host.llm.providers().then(setProviders, () => setProviders([]));
  }, [host]);
  const splitProvider = providers.find((p) => p.id === storedProviderId) ?? providers[0] ?? null;

  /** 改当前项目文档并落盘；失败时提示，状态不变。 */
  const mutate = useCallback(
    async (change: (current: ProjectDoc) => ProjectDoc): Promise<ProjectDoc | null> => {
      const projectId = docRef.current?.projectId;
      if (!projectId) return null;
      try {
        const next = await store.mutateProject(projectId, change);
        if (docRef.current?.projectId === projectId) setDoc(next);
        return next;
      } catch (error) {
        fail("saveFailed", error);
        return null;
      }
    },
    [fail, store],
  );

  const createProject = async () => {
    if (!workspaceId) {
      host.notify(t("needWorkspace"), "warning");
      return;
    }
    try {
      const project = await store.createProject(workspaceId, t("newProjectTitle", { number: projects.length + 1 }));
      setProjects((current) => [project, ...current]);
      setSelectedProjectId(project.id);
    } catch (error) {
      fail("saveFailed", error);
    }
  };

  const renameProject = async (title: string) => {
    if (!selectedProject || title === selectedProject.title) return;
    try {
      const updated = await store.updateProject(selectedProject.id, { title });
      setProjects((current) => current.map((p) => (p.id === updated.id ? updated : p)));
    } catch (error) {
      fail("saveFailed", error);
    }
  };

  const deleteProject = async () => {
    if (!selectedProject) return;
    try {
      await store.deleteProject(selectedProject.id);
      const rest = projects.filter((p) => p.id !== selectedProject.id);
      setProjects(rest);
      setSelectedProjectId(rest[0]?.id ?? null);
    } catch (error) {
      fail("saveFailed", error);
    }
  };

  const createEpisode = async () => {
    let createdId: string | null = null;
    await mutate((current) => {
      const result = addEpisode(current, t("newEpisodeTitle", { number: current.episodes.length + 1 }));
      createdId = result.episode.id;
      return result.doc;
    });
    if (createdId) setSelectedEpisodeId(createdId);
  };

  const withEpisode = (fn: (episodeId: string) => Promise<unknown>) => (selectedEpisodeId ? fn(selectedEpisodeId) : Promise.resolve());

  const renameEpisode = (title: string) =>
    withEpisode((id) => (title === selectedEpisode?.title ? Promise.resolve() : mutate((d) => updateEpisode(d, id, { title }))));
  const deleteEpisode = () => withEpisode((id) => mutate((d) => removeEpisode(d, id)));
  const saveScreenplay = () =>
    withEpisode((id) =>
      screenplayDraft === (selectedEpisode?.screenplay ?? "") ? Promise.resolve() : mutate((d) => updateEpisode(d, id, { screenplay: screenplayDraft })),
    );

  const addShot = () => withEpisode((id) => mutate((d) => appendShots(d, id, [{}])));
  const patchShot = (shot: DramaShot, patch: ShotPatch) => withEpisode((id) => mutate((d) => updateShot(d, id, shot.id, patch)));
  const moveShotBy = (shot: DramaShot, delta: number) => withEpisode((id) => mutate((d) => moveShot(d, id, shot.id, delta)));
  const removeShotIds = async (ids: Iterable<string>) => {
    const doomed = [...ids];
    await withEpisode((id) => mutate((d) => removeShots(d, id, doomed)));
    setSelectedShotIds((current) => new Set([...current].filter((id) => !doomed.includes(id))));
  };

  const toggleShot = (shotId: string) =>
    setSelectedShotIds((current) => {
      const next = new Set(current);
      if (next.has(shotId)) next.delete(shotId);
      else next.add(shotId);
      return next;
    });
  const selectAllShots = (all: boolean) => setSelectedShotIds(all ? new Set(shots.map((s) => s.id)) : new Set());

  const copyPrompts = async () => {
    const targets = selectedShotIds.size > 0 ? shots.filter((s) => selectedShotIds.has(s.id)) : shots;
    const prompts = targets.map((s) => s.prompt.trim()).filter(Boolean);
    try {
      await navigator.clipboard.writeText(prompts.join("\n\n"));
      host.notify(t("copied", { count: prompts.length }), "success");
    } catch (error) {
      fail("saveFailed", error);
    }
  };

  async function splitScreenplay() {
    const episodeId = selectedEpisodeId;
    const screenplay = screenplayDraft.trim();
    if (!episodeId || !screenplay) return;
    if (!splitProvider) {
      host.notify(t("noProviders"), "error");
      return;
    }
    setSplitting(true);
    try {
      await saveScreenplay();
      const reply = await host.llm.complete({
        providerId: splitProvider.id,
        system: SPLIT_SYSTEM_PROMPT,
        prompt: screenplay,
        maxTokens: SPLIT_MAX_TOKENS,
      });
      const parsed = parseShotsReply(reply);
      if (parsed.length === 0) throw new Error(t("splitEmpty"));
      const saved = await mutate((d) => appendShots(d, episodeId, parsed));
      if (saved) host.notify(t("splitDone", { count: parsed.length }), "success");
    } catch (error) {
      host.notify(t("splitFailed", { message: messageOf(error, t) }), "error");
    } finally {
      setSplitting(false);
    }
  }

  return {
    projects,
    selectedProject,
    selectProject: setSelectedProjectId,
    createProject,
    renameProject,
    deleteProject,
    episodes,
    selectedEpisode,
    selectEpisode: setSelectedEpisodeId,
    createEpisode,
    renameEpisode,
    deleteEpisode,
    screenplayDraft,
    setScreenplayDraft,
    saveScreenplay,
    providers,
    splitProviderId: splitProvider?.id ?? null,
    setSplitProviderId: (id: string) => host.storage.set(PROVIDER_PREF_KEY, id),
    splitting,
    splitScreenplay,
    shots,
    addShot,
    patchShot,
    moveShotBy,
    removeShotIds,
    selectedShotIds,
    toggleShot,
    selectAllShots,
    copyPrompts,
  };
}

export type DramaStudioState = ReturnType<typeof useDramaStudio>;
