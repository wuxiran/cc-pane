// 显示一段身份信息（账号名、邮箱、中转地址…）。开了「截图隐藏账号」时渲染占位，原文不进 DOM，
// 所以悬停和复制都拿不到。编辑表单的输入框不要用它。
import { useSensitive } from "@/hooks/useSensitive";
import type { SensitiveKind } from "@/lib/sensitiveText";
import { cn } from "@/lib/utils";

interface SensitiveTextProps {
  value: string | null | undefined;
  kind?: SensitiveKind;
  className?: string;
}

export default function SensitiveText({ value, kind = "text", className }: SensitiveTextProps) {
  const mask = useSensitive();
  const shown = mask(value, kind);
  const masked = shown !== (value ?? "");
  return (
    <span data-sensitive={masked ? "masked" : undefined} className={className ? cn(className) : undefined}>
      {shown}
    </span>
  );
}
