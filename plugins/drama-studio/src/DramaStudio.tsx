// 短剧制作台全屏页（移植自内置版 web/components/drama/DramaStudio.tsx）。
import { useMemo } from "react";
import { Clapperboard, Trash2 } from "lucide-react";
import { Button, EmptyState, Input } from "@ccpanes/ui";
import type { PluginHost } from "../../types/host";
import { useConfirm } from "./ConfirmDialog";
import { useCurrentWorkspace } from "./workspace";
import { makeTranslate, type Translate } from "./i18n";
import ScreenplayEditor from "./ScreenplayEditor";
import ShotList from "./ShotList";
import Sidebar from "./Sidebar";
import type { DramaStore } from "./store";
import { useDramaStudio, type DramaStudioState } from "./useDramaStudio";

export interface DramaStudioProps {
  host: PluginHost;
  store: DramaStore;
  ready: Promise<unknown>;
}

export default function DramaStudio({ host, store, ready }: DramaStudioProps) {
  const lang = host.useLang();
  const t = useMemo(() => makeTranslate(lang), [lang]);
  const workspace = useCurrentWorkspace(host);
  const studio = useDramaStudio({ host, store, ready, workspaceId: workspace?.id ?? null, t });
  const [confirm, confirmElement] = useConfirm(t);

  return (
    <div className="ccp-drama" data-testid="drama-studio">
      <header className="ccp-drama-header">
        <Clapperboard className="ccp-drama-accent" aria-hidden="true" />
        <h1>{t("studioTitle")}</h1>
        <span className="ccp-drama-muted ccp-drama-subtitle">{t("studioSubtitle")}</span>
        {workspace ? <span className="ccp-drama-muted ccp-drama-workspace">{t("workspaceLabel", { name: workspace.alias || workspace.name })}</span> : null}
      </header>
      {!workspace ? (
        <div className="ccp-drama-fill"><EmptyState icon={<Clapperboard aria-hidden="true" />} title={t("needWorkspace")} /></div>
      ) : (
        <div className="ccp-drama-body">
          <Sidebar
            t={t}
            projects={studio.projects}
            selectedProjectId={studio.selectedProject?.id ?? null}
            onSelectProject={studio.selectProject}
            onCreateProject={() => void studio.createProject()}
            episodes={studio.episodes}
            selectedEpisodeId={studio.selectedEpisode?.id ?? null}
            onSelectEpisode={studio.selectEpisode}
            onCreateEpisode={() => void studio.createEpisode()}
          />
          <main className="ccp-drama-main">
            <MainPane studio={studio} t={t} confirm={confirm} />
          </main>
        </div>
      )}
      {confirmElement}
    </div>
  );
}

function MainPane({ studio, t, confirm }: { studio: DramaStudioState; t: Translate; confirm: (message: string) => Promise<boolean> }) {
  const { selectedProject, selectedEpisode } = studio;
  if (!selectedProject) return <div className="ccp-drama-fill"><EmptyState title={t("selectEpisodeHint")} /></div>;

  const askThen = (message: string, action: () => unknown) => async () => {
    if (await confirm(message)) await action();
  };

  return (
    <>
      <div className="ccp-drama-titlebar">
        <Input
          key={`p-${selectedProject.id}-${selectedProject.title}`}
          className="ccp-drama-title-input"
          aria-label={t("renameProject")}
          defaultValue={selectedProject.title}
          onBlur={(event) => void studio.renameProject(event.target.value.trim() || selectedProject.title)}
        />
        <Button
          variant="ghost"
          size="sm"
          className="ccp-drama-icon-btn"
          aria-label={t("deleteProject")}
          title={t("deleteProject")}
          onClick={askThen(t("deleteProjectConfirm", { title: selectedProject.title }), studio.deleteProject)}
        >
          <Trash2 aria-hidden="true" />
        </Button>
        {selectedEpisode ? (
          <>
            <span className="ccp-drama-muted">/</span>
            <Input
              key={`e-${selectedEpisode.id}-${selectedEpisode.title}`}
              className="ccp-drama-title-input"
              aria-label={t("renameEpisode")}
              defaultValue={selectedEpisode.title}
              onBlur={(event) => void studio.renameEpisode(event.target.value.trim() || selectedEpisode.title)}
            />
            <Button
              variant="ghost"
              size="sm"
              className="ccp-drama-icon-btn"
              aria-label={t("deleteEpisode")}
              title={t("deleteEpisode")}
              onClick={askThen(t("deleteEpisodeConfirm", { title: selectedEpisode.title }), studio.deleteEpisode)}
            >
              <Trash2 aria-hidden="true" />
            </Button>
          </>
        ) : null}
      </div>
      {!selectedEpisode ? (
        <div className="ccp-drama-fill"><EmptyState title={t("selectEpisodeHint")} /></div>
      ) : (
        <>
          <ScreenplayEditor
            t={t}
            draft={studio.screenplayDraft}
            onChange={studio.setScreenplayDraft}
            onBlur={() => void studio.saveScreenplay()}
            providers={studio.providers}
            providerId={studio.splitProviderId}
            onProviderChange={studio.setSplitProviderId}
            splitting={studio.splitting}
            onSplit={() => void studio.splitScreenplay()}
          />
          <ShotList
            t={t}
            shots={studio.shots}
            selectedIds={studio.selectedShotIds}
            onToggle={studio.toggleShot}
            onSelectAll={studio.selectAllShots}
            onAdd={() => void studio.addShot()}
            onPatch={(shot, patch) => void studio.patchShot(shot, patch)}
            onMove={(shot, delta) => void studio.moveShotBy(shot, delta)}
            onRemove={(ids) => {
              if (ids.length === 1) void studio.removeShotIds(ids);
              else void askThen(t("deleteSelectedConfirm", { count: ids.length }), () => studio.removeShotIds(ids))();
            }}
            onCopyPrompts={() => void studio.copyPrompts()}
          />
        </>
      )}
    </>
  );
}
