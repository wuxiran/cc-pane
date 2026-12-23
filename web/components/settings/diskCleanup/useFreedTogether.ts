import { useEffect, useState } from "react";
import { diskCleanupService } from "@/services/diskCleanupService";
import type { DiskArtifactUsage } from "@/types/diskCleanup";
import { handleErrorSilent } from "@/utils";

/**
 * 每组目录一起清理能腾出的空间，按组的顺序返回。还没算出来的组是 undefined，
 * 调用方先用逐个相加的结果：它只会偏小，不会多报。
 * `usage` 为 null 时不计算；它一变就重算。
 */
export function useFreedTogether(
  groups: readonly string[][],
  usage: Readonly<Record<string, DiskArtifactUsage>> | null,
): readonly (number | undefined)[] {
  const key = JSON.stringify(groups);
  const [result, setResult] = useState<{ key: string; usage: typeof usage; sizes: number[] } | null>(null);
  useEffect(() => {
    if (!usage) return;
    let current = true;
    diskCleanupService.estimate(JSON.parse(key) as string[][])
      .then((sizes) => { if (current) setResult({ key, usage, sizes }); })
      .catch((error: unknown) => handleErrorSilent(error, "estimate disk cleanup"));
    return () => { current = false; };
  }, [key, usage]);
  return result && result.key === key && result.usage === usage ? result.sizes : [];
}
