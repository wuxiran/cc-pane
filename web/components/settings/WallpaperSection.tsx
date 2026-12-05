// 壁纸设置分区（仅 Tauri 桌面端注册；Web 端整块不渲染，门控在 SettingsPaneContent）。
// 只管静态图片；视频壁纸和背景音乐在官方插件 live-wallpaper（插件页里设置）。
// 选文件走 plugin-dialog 的 open()（范例 LauncherInjectionRow），
// 导入后仅存 wallpapers_dir 下的受控相对文件名。
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import { toastErr } from "@/lib/feedback";
import { Button } from "@/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import WallpaperPreview from "@/components/settings/WallpaperPreview";
import { SearchableSetting } from "./SettingsSearchContext";
import {
  SettingsBlock,
  SettingsRangeControl,
  SettingsRow,
  SettingsSection,
  SettingsSwitchRow,
} from "./layout";
import { wallpaperService } from "@/services";
import { getErrorMessage } from "@/utils";
import type { WallpaperFit, WallpaperSettings } from "@/types";

interface WallpaperSectionProps {
  value: WallpaperSettings;
  onChange: (value: WallpaperSettings) => void;
}

const FIT_OPTIONS: WallpaperFit[] = ["cover", "contain", "tile", "center"];

export default function WallpaperSection({ value, onChange }: WallpaperSectionProps) {
  const { t } = useTranslation("settings");
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);

  function update<K extends keyof WallpaperSettings>(key: K, v: WallpaperSettings[K]) {
    onChange({ ...value, [key]: v });
  }

  const fitLabels: Record<WallpaperFit, string> = {
    cover: t("wallpaperFit_cover"),
    contain: t("wallpaperFit_contain"),
    tile: t("wallpaperFit_tile"),
    center: t("wallpaperFit_center"),
  };

  // 预览：settings 页内独立解析（与工作空间无关，看的是全局配置本身）
  useEffect(() => {
    let cancelled = false;
    setPreviewUrl(null);
    if (value.kind === "image" && value.file) {
      wallpaperService
        .resolveWallpaperAsset(value.file, "image")
        .then((url) => {
          if (!cancelled) setPreviewUrl(url);
        })
        .catch(() => {
          if (!cancelled) setPreviewUrl(null);
        });
    }
    return () => {
      cancelled = true;
    };
  }, [value.kind, value.file]);

  async function pickImage() {
    setImporting(true);
    try {
      const selected = await openFileDialog({
        multiple: false,
        filters: [
          {
            name: t("wallpaperImageFilter"),
            extensions: ["png", "jpg", "jpeg", "webp", "gif", "avif"],
          },
        ],
      });
      if (typeof selected !== "string") return;
      const previousFile = value.kind === "image" ? value.file : null;
      const info = await wallpaperService.importWallpaper(selected, "image");
      onChange({ ...value, enabled: true, kind: "image", file: info.name });
      // 旧图已被替换：从壁纸库清掉，避免孤儿文件堆积
      if (previousFile && previousFile !== info.name) {
        await wallpaperService.removeWallpaper(previousFile).catch(() => {});
      }
    } catch (err) {
      toastErr(t("wallpaperImportFailed", { error: getErrorMessage(err) }));
    } finally {
      setImporting(false);
    }
  }

  async function clearImage() {
    // 老配置的视频文件（kind=video）留给 live-wallpaper 插件交接，不从壁纸库删
    const previousFile = value.kind === "image" ? value.file : null;
    onChange({ ...value, enabled: false, kind: "none", file: null });
    if (previousFile) {
      await wallpaperService.removeWallpaper(previousFile).catch(() => {});
    }
  }

  function sliderRow(
    id: string,
    label: string,
    current: number,
    min: number,
    max: number,
    step: number,
    format: (v: number) => string,
    apply: (v: number) => void,
    description?: string,
  ) {
    return (
      <SettingsRow
        title={label}
        description={description}
        htmlFor={id}
        control={(
          <SettingsRangeControl
            id={id}
            value={current}
            min={min}
            max={max}
            step={step}
            format={format}
            onChange={apply}
          />
        )}
      />
    );
  }

  const percent = (v: number) => `${Math.round(v * 100)}%`;
  const selectTriggerClass = "w-44 shrink-0 bg-[var(--app-content)] text-[length:var(--text-row)]";

  return (
    <>
      <SettingsSection title={t("wallpaper")} description={t("wallpaperDesc")}>
        <SettingsSwitchRow
          id="wallpaper-enabled"
          title={t("wallpaperEnabled")}
          checked={value.enabled}
          onCheckedChange={(checked) => update("enabled", checked)}
        />
        {/* 图片选择 + 预览缩略图 */}
        <SettingsRow
          title={t("wallpaperImage")}
          description={t("wallpaperImageHint")}
          control={(
            <>
              <Button size="sm" variant="secondary" disabled={importing} onClick={pickImage}>
                {t("wallpaperPickImage")}
              </Button>
              {value.file && (
                <Button size="sm" variant="ghost" onClick={clearImage}>
                  {t("wallpaperClearImage")}
                </Button>
              )}
            </>
          )}
        >
          {previewUrl ? (
            <img
              src={previewUrl}
              alt=""
              className="h-20 w-32 rounded-md border border-[var(--app-border)] object-cover"
            />
          ) : (
            <div className="flex h-20 w-32 items-center justify-center rounded-md border border-dashed border-[var(--app-border)] text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
              {t("wallpaperNoImage")}
            </div>
          )}
        </SettingsRow>
        <SettingsRow
          title={t("wallpaperFit")}
          htmlFor="wallpaper-fit"
          control={(
            <Select value={value.fit} onValueChange={(next) => update("fit", next as WallpaperFit)}>
              <SelectTrigger id="wallpaper-fit" aria-label={t("wallpaperFit")} className={selectTriggerClass}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {FIT_OPTIONS.map((fit) => (
                  <SelectItem key={fit} value={fit}>{fitLabels[fit]}</SelectItem>
                ))}
              </SelectContent>
            </Select>
          )}
        />
      </SettingsSection>

      <SearchableSetting sectionId="wallpaper-sliders">
        <SettingsSection title={t("wallpaperGroups.effects")}>
          {/* 「壁纸浓度」调低是壁纸变淡，「终端底色浓度」调低是壁纸变清楚——
              两条方向相反，实测用户会把两条一起拉到最左，必须写明 */}
          {sliderRow("wallpaper-opacity", t("wallpaperOpacity"), value.opacity, 0.1, 1, 0.05, percent, (v) => update("opacity", v), t("wallpaperOpacityHint"))}
          {sliderRow("wallpaper-blur", t("wallpaperBlur"), value.blur, 0, 64, 1, (v) => `${v}px`, (v) => update("blur", v))}
          {sliderRow("wallpaper-dim", t("wallpaperDim"), value.dim, 0, 0.9, 0.05, percent, (v) => update("dim", v))}
          {sliderRow(
            "wallpaper-terminal-opacity",
            t("wallpaperTerminalOpacity"),
            value.terminalOpacity,
            0,
            1,
            0.05,
            percent,
            (v) => update("terminalOpacity", v),
            t("wallpaperTerminalOpacityHint"),
          )}
          {sliderRow(
            "wallpaper-glass-blur",
            t("wallpaperGlassBlur"),
            value.glassBlur,
            0,
            24,
            1,
            (v) => `${v}px`,
            (v) => update("glassBlur", v),
            t("wallpaperGlassBlurHint"),
          )}
          <SettingsBlock>
            <WallpaperPreview
              wallpaper={value}
              assetUrl={previewUrl}
              label={t("wallpaperPreview")}
            />
          </SettingsBlock>
        </SettingsSection>
      </SearchableSetting>

    </>
  );
}
