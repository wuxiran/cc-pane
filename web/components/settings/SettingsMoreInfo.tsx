/**
 * 设置说明「一行短句 + ⓘ 了解更多」：短句常驻，细节（覆盖范围、例外、生效时机）收进悬停提示，
 * 避免一行说明写成一整段。复用 providers 里的 HintIcon，保持全应用同一种 ⓘ 样式。
 */
import type { ReactNode } from "react";
import { HintIcon } from "@/components/providers/launchProfileParts";

export function SettingsMoreInfo({ children, detail }: { children: ReactNode; detail: string }) {
  return (
    <span className="inline-flex items-start gap-1">
      <span>{children}</span>
      <span className="mt-[3px]">
        <HintIcon text={detail} />
      </span>
    </span>
  );
}
