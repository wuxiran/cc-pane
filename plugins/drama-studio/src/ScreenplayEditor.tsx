// 剧本编辑 + LLM 拆分镜（移植自内置版 DramaEpisodeEditor.tsx 的剧本部分），镜头列表见 ShotList。
import { Sparkles } from "lucide-react";
import { Button, Select, Textarea } from "@ccpanes/ui";
import type { LlmProviderInfo } from "../../types/host";
import type { Translate } from "./i18n";

export interface ScreenplayEditorProps {
  t: Translate;
  draft: string;
  onChange: (value: string) => void;
  onBlur: () => void;
  providers: LlmProviderInfo[];
  providerId: string | null;
  onProviderChange: (id: string) => void;
  splitting: boolean;
  onSplit: () => void;
}

export default function ScreenplayEditor({
  t, draft, onChange, onBlur, providers, providerId, onProviderChange, splitting, onSplit,
}: ScreenplayEditorProps) {
  return (
    <section className="ccp-drama-section">
      <div className="ccp-drama-toolbar">
        <span className="ccp-drama-label">{t("screenplay")}</span>
        <div className="ccp-drama-toolbar-end">
          {providers.length > 1 ? (
            <Select
              aria-label={t("provider")}
              value={providerId ?? ""}
              options={providers.map((provider) => ({ value: provider.id, label: provider.name }))}
              onChange={onProviderChange}
            />
          ) : null}
          <Button
            variant="primary"
            size="sm"
            loading={splitting}
            disabled={!draft.trim()}
            onClick={onSplit}
            data-testid="drama-split-shots"
          >
            {splitting ? null : <Sparkles aria-hidden="true" />}
            {splitting ? t("splitting") : t("splitShots")}
          </Button>
        </div>
      </div>
      <Textarea
        className="ccp-drama-screenplay"
        data-testid="drama-screenplay"
        aria-label={t("screenplay")}
        rows={8}
        value={draft}
        placeholder={t("screenplayPlaceholder")}
        onChange={(event) => onChange(event.target.value)}
        onBlur={onBlur}
      />
    </section>
  );
}
