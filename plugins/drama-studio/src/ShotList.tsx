// 镜头列表：逐条编辑（失焦保存）、上下移动、勾选后批量删除 / 复制提示词。
import { ArrowDown, ArrowUp, Copy, Plus, Trash2 } from "lucide-react";
import { Button, EmptyState, Input, Textarea } from "@ccpanes/ui";
import type { Translate } from "./i18n";
import type { DramaShot, ShotPatch } from "./types";

export interface ShotListProps {
  t: Translate;
  shots: DramaShot[];
  selectedIds: ReadonlySet<string>;
  onToggle: (shotId: string) => void;
  onSelectAll: (all: boolean) => void;
  onAdd: () => void;
  onPatch: (shot: DramaShot, patch: ShotPatch) => void;
  onMove: (shot: DramaShot, delta: number) => void;
  onRemove: (shotIds: string[]) => void;
  onCopyPrompts: () => void;
}

export default function ShotList(props: ShotListProps) {
  const { t, shots, selectedIds, onToggle, onSelectAll, onAdd, onRemove, onCopyPrompts } = props;
  const allSelected = shots.length > 0 && shots.every((shot) => selectedIds.has(shot.id));
  return (
    <section className="ccp-drama-section ccp-drama-shots">
      <div className="ccp-drama-toolbar">
        <span className="ccp-drama-label">{t("shots")}</span>
        <span className="ccp-drama-muted">{t("shotCount", { count: shots.length })}</span>
        {shots.length > 0 ? (
          <label className="ccp-drama-check">
            <input type="checkbox" checked={allSelected} onChange={() => onSelectAll(!allSelected)} />
            {allSelected ? t("clearSelection") : t("selectAll")}
          </label>
        ) : null}
        <div className="ccp-drama-toolbar-end">
          {selectedIds.size > 0 ? (
            <>
              <span className="ccp-drama-muted">{t("selectedCount", { count: selectedIds.size })}</span>
              <Button size="sm" variant="danger" data-testid="drama-delete-selected" onClick={() => onRemove([...selectedIds])}>
                <Trash2 aria-hidden="true" />{t("deleteSelected")}
              </Button>
            </>
          ) : null}
          {shots.length > 0 ? (
            <Button size="sm" onClick={onCopyPrompts}>
              <Copy aria-hidden="true" />{t("copyPrompts")}
            </Button>
          ) : null}
          <Button size="sm" data-testid="drama-add-shot" onClick={onAdd}>
            <Plus aria-hidden="true" />{t("addShot")}
          </Button>
        </div>
      </div>
      <div className="ccp-drama-shot-list">
        {shots.map((shot, index) => (
          <ShotRow key={shot.id} {...props} shot={shot} index={index} last={index === shots.length - 1} selected={selectedIds.has(shot.id)} onToggle={onToggle} />
        ))}
        {shots.length === 0 ? <EmptyState title={t("noShots")} /> : null}
      </div>
    </section>
  );
}

interface ShotRowProps extends ShotListProps {
  shot: DramaShot;
  index: number;
  last: boolean;
  selected: boolean;
}

function ShotRow({ t, shot, index, last, selected, onToggle, onPatch, onMove, onRemove }: ShotRowProps) {
  const save = (field: keyof ShotPatch) => (event: { target: { value: string } }) => {
    if (event.target.value !== shot[field]) onPatch(shot, { [field]: event.target.value });
  };
  return (
    <div className="ccp-drama-shot" data-testid={`drama-shot-${shot.id}`} aria-selected={selected}>
      <div className="ccp-drama-shot-gutter">
        <input type="checkbox" aria-label={t("selectShot")} checked={selected} onChange={() => onToggle(shot.id)} />
        <span className="ccp-drama-muted">#{index + 1}</span>
      </div>
      <div className="ccp-drama-shot-fields">
        <Input defaultValue={shot.title} placeholder={t("shotTitle")} aria-label={t("shotTitle")} onBlur={save("title")} />
        <Textarea rows={2} className="ccp-drama-dialogue" defaultValue={shot.dialogue} placeholder={t("dialoguePlaceholder")} aria-label={t("dialoguePlaceholder")} onBlur={save("dialogue")} />
        <Textarea rows={3} className="ccp-drama-prompt" defaultValue={shot.prompt} placeholder={t("shotPrompt")} aria-label={t("shotPrompt")} onBlur={save("prompt")} />
      </div>
      <div className="ccp-drama-shot-actions">
        <Button variant="ghost" size="sm" className="ccp-drama-icon-btn" aria-label={t("moveUp")} title={t("moveUp")} disabled={index === 0} onClick={() => onMove(shot, -1)}>
          <ArrowUp aria-hidden="true" />
        </Button>
        <Button variant="ghost" size="sm" className="ccp-drama-icon-btn" aria-label={t("moveDown")} title={t("moveDown")} disabled={last} onClick={() => onMove(shot, 1)}>
          <ArrowDown aria-hidden="true" />
        </Button>
        <Button variant="ghost" size="sm" className="ccp-drama-icon-btn" aria-label={t("removeShot")} title={t("removeShot")} onClick={() => onRemove([shot.id])}>
          <Trash2 aria-hidden="true" />
        </Button>
      </div>
    </div>
  );
}
