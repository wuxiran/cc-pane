// 左栏：项目列表 + 选中项目的分集列表（移植自内置版 DramaSidebar.tsx）。
import { Plus } from "lucide-react";
import { Button, Tooltip } from "@ccpanes/ui";
import type { Translate } from "./i18n";
import type { DramaEpisode, DramaProject } from "./types";

export interface SidebarProps {
  t: Translate;
  projects: DramaProject[];
  selectedProjectId: string | null;
  onSelectProject: (id: string) => void;
  onCreateProject: () => void;
  episodes: DramaEpisode[];
  selectedEpisodeId: string | null;
  onSelectEpisode: (id: string) => void;
  onCreateEpisode: () => void;
}

function AddButton({ label, onClick }: { label: string; onClick: () => void }) {
  return (
    <Tooltip content={label} side="left">
      <Button variant="ghost" size="sm" className="ccp-drama-icon-btn" aria-label={label} onClick={onClick}>
        <Plus aria-hidden="true" />
      </Button>
    </Tooltip>
  );
}

export default function Sidebar({
  t, projects, selectedProjectId, onSelectProject, onCreateProject,
  episodes, selectedEpisodeId, onSelectEpisode, onCreateEpisode,
}: SidebarProps) {
  return (
    <aside className="ccp-drama-sidebar">
      <div className="ccp-drama-sidebar-head">
        <span>{t("projects")}</span>
        <AddButton label={t("newProject")} onClick={onCreateProject} />
      </div>
      {projects.length === 0 ? <p className="ccp-drama-muted ccp-drama-sidebar-empty">{t("noProjects")}</p> : null}
      {projects.map((project) => (
        <button
          key={project.id}
          type="button"
          className="ccp-drama-row"
          aria-current={project.id === selectedProjectId ? "true" : undefined}
          onClick={() => onSelectProject(project.id)}
        >
          <span className="ccp-drama-row-title">{project.title}</span>
        </button>
      ))}
      {selectedProjectId ? (
        <>
          <div className="ccp-drama-sidebar-head ccp-drama-sidebar-divider">
            <span>{t("episodes")}</span>
            <AddButton label={t("newEpisode")} onClick={onCreateEpisode} />
          </div>
          {episodes.map((episode, index) => (
            <button
              key={episode.id}
              type="button"
              className="ccp-drama-row"
              aria-current={episode.id === selectedEpisodeId ? "true" : undefined}
              onClick={() => onSelectEpisode(episode.id)}
            >
              <span className="ccp-drama-row-title">{t("episodeLabel", { number: index + 1 })} · {episode.title}</span>
            </button>
          ))}
        </>
      ) : null}
    </aside>
  );
}
