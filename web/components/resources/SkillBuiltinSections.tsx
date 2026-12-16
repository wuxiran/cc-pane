// 资源库之外、也按启动档生效的技能：CC-Panes 内置（逐条开关）、工作空间技能和 CLI 自带技能（整组开关，条目只读）。
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ChevronRight } from "lucide-react";
import { EXTERNAL_SKILL_GROUPS, TOOL_LABELS } from "@/components/providers/launchProfileHelpers";
import { HintIcon } from "@/components/providers/launchProfileParts";
import { useDescriptionLang } from "@/hooks/useDescriptionLang";
import { skillService } from "@/services/skillService";
import type { BundledSkill, DiscoveredExternalSkill, ProjectSkill } from "@/types";
import { handleErrorSilent } from "@/utils/errorHandler";
import type { SkillDetailTarget } from "./SkillDetailPanel";
import type { SkillChipRenderer } from "./SkillLibrarySection";
import SkillRow from "./SkillRow";
import { builtinSkillRows, bundledPolicyName } from "./skillLibraryModel";

const EXTERNAL_TITLE_KEY = {
  claude: "skillLibrary.externalClaude",
  codex: "skillLibrary.externalCodex",
  plugin: "skillLibrary.externalPlugin",
} as const;

function GroupCard({
  title,
  hint,
  count,
  chips,
  notice,
  children,
  testId,
  defaultOpen = true,
}: {
  title: string;
  hint?: string;
  count: number;
  /** 默认是否展开；只读或无需逐条操作的长列表默认收起，只露一行组头 */
  defaultOpen?: boolean;
  chips?: ReactNode;
  notice?: string | null;
  children: ReactNode;
  testId: string;
}) {
  const { t } = useTranslation("settings");
  const [open, setOpen] = useState(defaultOpen);
  return (
    <div className="rounded-lg border" style={{ borderColor: "var(--app-border)" }} data-testid={testId}>
      <div className={`flex flex-wrap items-center gap-x-2 gap-y-1 px-3 py-1.5 ${open ? "border-b" : ""}`} style={{ borderColor: "var(--app-border)" }}>
        <button
          type="button"
          className="flex items-center gap-1.5 text-left"
          aria-expanded={open}
          onClick={() => setOpen((value) => !value)}
        >
          <ChevronRight size={13} className={`shrink-0 transition-transform ${open ? "rotate-90" : ""}`} style={{ color: "var(--app-text-tertiary)" }} />
          <span className="text-xs font-medium" style={{ color: "var(--app-text-primary)" }}>{title}</span>
          <span className="text-[length:var(--text-micro)]" style={{ color: "var(--app-text-tertiary)" }}>{t("skillLibrary.groupCount", { count })}</span>
        </button>
        {hint && <HintIcon text={hint} />}
        <span className="flex-1" />
        {chips}
        {notice && <span role="status" className="basis-full text-[length:var(--text-micro)]" style={{ color: "var(--app-text-secondary)" }}>{notice}</span>}
      </div>
      <div className="divide-y" style={{ borderColor: "var(--app-border)" }} hidden={!open}>{children}</div>
    </div>
  );
}

interface SkillBuiltinSectionsProps extends SkillChipRenderer {
  workspaceName: string | null;
  selectedKey: string | null;
  onSelect: (target: SkillDetailTarget) => void;
  /** 工作空间技能在别处装 / 卸后自增，触发重新列出 */
  workspaceRevision?: number;
}

export default function SkillBuiltinSections({ workspaceName, selectedKey, onSelect, chips, notice, workspaceRevision = 0 }: SkillBuiltinSectionsProps) {
  const { t } = useTranslation("settings");
  const { describe } = useDescriptionLang();
  const [bundled, setBundled] = useState<BundledSkill[]>([]);
  const [external, setExternal] = useState<DiscoveredExternalSkill[]>([]);
  const [workspaceSkills, setWorkspaceSkills] = useState<ProjectSkill[]>([]);

  useEffect(() => {
    skillService.listBundledSkills().then(setBundled).catch((error) => handleErrorSilent(error, "list bundled skills"));
    skillService.listExternalSkills().then(setExternal).catch((error) => handleErrorSilent(error, "list external skills"));
  }, []);

  useEffect(() => {
    if (!workspaceName) {
      setWorkspaceSkills([]);
      return;
    }
    let cancelled = false;
    skillService.listWorkspaceSkills(workspaceName)
      .then((list) => { if (!cancelled) setWorkspaceSkills(list); })
      .catch((error) => handleErrorSilent(error, "list workspace skills"));
    return () => { cancelled = true; };
  }, [workspaceName, workspaceRevision]);

  // 默认核心技能排在前面，其余按后端清单补齐：custom 模式只挂勾选的内置技能，
  // 不列出来就再也打不开。后端清单的名字不带前缀，策略里存的是 `ccpanes-<name>`。
  const builtins = useMemo(() => builtinSkillRows(bundled).map((name) => {
    const info = bundled.find((item) => bundledPolicyName(item.name) === name);
    return { name, description: info ? describe(info.descriptions ?? {}, info.description) || null : null };
  }), [bundled, describe]);

  const externalGroups = EXTERNAL_SKILL_GROUPS.map((group) => ({
    ...group,
    skills: external.filter((skill) => skill.source.kind === group.kind),
  })).filter((group) => group.skills.length > 0);
  // 其余 CLI 自带的技能：启动档没有对应开关，只读列出
  const otherGroups = [...new Set(external.map((skill) => skill.source.kind))]
    .filter((kind) => !EXTERNAL_SKILL_GROUPS.some((group) => group.kind === kind))
    .map((kind) => ({
      kind,
      name: (TOOL_LABELS as Record<string, string>)[kind] || kind,
      skills: external.filter((skill) => skill.source.kind === kind),
    }));
  const externalRows = (skills: DiscoveredExternalSkill[]) => skills.map((skill) => {
    const key = `ext:${skill.id}`;
    return (
      <SkillRow
        key={skill.id}
        rowKey={skill.id}
        name={skill.name}
        description={skill.description}
        current={selectedKey === key}
        onSelect={() => onSelect({ kind: "external", key, skill })}
        testId="skill-external-row"
      />
    );
  });

  return (
    <section className="mb-5 space-y-2" aria-label={t("skillLibrary.builtinTitle")}>
      <GroupCard title={t("skillLibrary.builtinTitle")} hint={t("skillLibrary.builtinHint")} count={builtins.length} testId="skill-builtin-group" defaultOpen={false}>
        {builtins.map((skill) => {
          const key = `builtin:${skill.name}`;
          return (
            <SkillRow
              key={skill.name}
              rowKey={skill.name}
              name={skill.name}
              description={skill.description}
              current={selectedKey === key}
              onSelect={() => onSelect({ kind: "builtin", key, name: skill.name, description: skill.description })}
              notice={notice(key)}
              trailing={chips(key, skill.name, { kind: "builtin", name: skill.name })}
              testId="skill-builtin-row"
            />
          );
        })}
      </GroupCard>

      {workspaceName && (
        <GroupCard
          title={t("skillLibrary.workspaceTitle", { name: workspaceName })}
          hint={t("skillLibrary.readOnlyHint")}
          count={workspaceSkills.length}
          chips={chips("group:includeWorkspaceSkills", t("skillLibrary.workspaceTitle", { name: workspaceName }), { kind: "group", key: "includeWorkspaceSkills" })}
          notice={notice("group:includeWorkspaceSkills")}
          testId="skill-workspace-group"
        >
          {workspaceSkills.length === 0 ? (
            <p className="px-3 py-3 text-xs" style={{ color: "var(--app-text-tertiary)" }}>{t("skillLibrary.workspaceEmpty")}</p>
          ) : workspaceSkills.map((skill) => {
            const key = `ws:${skill.relDir}`;
            return (
              <SkillRow
                key={skill.id}
                rowKey={skill.relDir}
                name={skill.name}
                description={skill.description}
                current={selectedKey === key}
                onSelect={() => onSelect({ kind: "workspace", key, workspaceName, skill })}
                testId="skill-workspace-row"
              />
            );
          })}
        </GroupCard>
      )}

      {externalGroups.map((group) => {
        const groupKey = `group:${group.policyKey}`;
        const title = t(EXTERNAL_TITLE_KEY[group.kind]);
        return (
          <GroupCard
            key={group.kind}
            title={title}
            hint={t("skillLibrary.readOnlyHint")}
            count={group.skills.length}
            chips={chips(groupKey, title, { kind: "group", key: group.policyKey })}
            notice={notice(groupKey)}
            testId="skill-external-group"
            defaultOpen={false}
          >
            {externalRows(group.skills)}
          </GroupCard>
        );
      })}
      {otherGroups.map((group) => (
        <GroupCard
          key={group.kind}
          title={t("skillLibrary.externalOther", { name: group.name })}
          hint={t("skillLibrary.externalOtherHint", { name: group.name })}
          count={group.skills.length}
          testId="skill-external-group"
          defaultOpen={false}
        >
          {externalRows(group.skills)}
        </GroupCard>
      ))}
    </section>
  );
}
