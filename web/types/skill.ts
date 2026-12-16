/** Skill 完整信息 */
export interface SkillInfo {
  name: string;
  content: string;
  filePath: string;
}

/** Skill 摘要（列表展示用） */
export interface SkillSummary {
  name: string;
  preview: string;
  filePath: string;
}

/** 市场条目来源：自维护清单 / anthropics 官方仓库自动发现 / skills.sh 搜索 */
export type SkillMarketSource = "curated" | "anthropics" | "skills-sh";

export interface SkillMarketEntry {
  id: string;
  name: string;
  description?: string | null;
  category?: string | null;
  tags: string[];
  version: string;
  license?: string | null;
  homepageUrl?: string | null;
  /** 单文件技能：SKILL.md 直链（需配 sha256） */
  contentUrl?: string | null;
  sha256?: string | null;
  recommended: boolean;
  source: SkillMarketSource | string;
  /** 目录型技能：GitHub owner/repo */
  repo?: string | null;
  /** 目录型技能：仓库内文件夹（搜索结果只带 leaf，安装时解析） */
  path?: string | null;
  gitRef?: string | null;
  featured: boolean;
  installs?: number | null;
}

export interface InstalledUserSkill {
  id: string;
  name: string;
  description?: string | null;
  category?: string | null;
  tags: string[];
  version: string;
  license?: string | null;
  homepageUrl?: string | null;
  sourceUrl?: string | null;
  contentSha256: string;
  installedAt: string;
  filePath?: string | null;
}

/** 来源：`plugin` 是 Claude Code 插件，其余 `kind` 是 CLI id（由后端 adapter 声明，不在这里枚举） */
export interface ExternalSkillSource {
  kind: string;
  /** 仅 `plugin` 有 */
  pluginId?: string;
}

export interface DiscoveredExternalSkill {
  id: string;
  name: string;
  description?: string | null;
  source: ExternalSkillSource;
  path: string;
  contentSha256: string;
  installedAt?: string | null;
}

/** 项目里各 CLI 扫描的技能根目录（相对项目，正斜杠） */
export interface ProjectSkillRoot {
  root: string;
  /** 原生读取该根目录的 CLI id */
  consumers: string[];
  recommended: boolean;
}

/** 项目级 Agent Skill：`<root>/<relDir>/SKILL.md` 目录 */
export interface ProjectSkill {
  /** `<root>::<relDir>` */
  id: string;
  name: string;
  description?: string | null;
  root: string;
  relDir: string;
  dirPath: string;
  skillMdPath: string;
  fileCount: number;
  hasScripts: boolean;
  consumers: string[];
}

export interface ProjectSkillContent {
  skill: ProjectSkill;
  content: string;
  /** 目录内文件（相对技能目录，SKILL.md 在首位） */
  files: string[];
}

export type ProjectSkillImportSource =
  | { kind: "user"; id: string }
  | { kind: "external"; id: string }
  | { kind: "project"; projectPath: string; root: string; relDir: string }
  | { kind: "workspace"; workspaceName: string; relDir: string }
  | { kind: "market"; entry: SkillMarketEntry }
  | { kind: "bundled"; name: string };

/** 工作空间下某个已注册项目里扫到的 Agent Skill */
export interface WorkspaceProjectSkill {
  projectPath: string;
  projectAlias?: string | null;
  skill: ProjectSkill;
}

/** 技能面板作用域：项目（仓库里的多根目录）或工作空间（单一插件目录，按会话挂载） */
export type SkillScope =
  | { kind: "project"; projectPath: string }
  | { kind: "workspace"; workspaceName: string };

export type SkillImportTarget =
  | { kind: "project"; projectPath: string; root: string }
  | { kind: "workspace"; workspaceName: string };

/** 工作空间技能在 ProjectSkill.root 里的逻辑根标签（与后端 WORKSPACE_SKILL_ROOT 一致） */
export const WORKSPACE_SKILL_ROOT = "workspace";

/** A CLI-native or session-level transport for portable CC-Panes Skills. */
export type SkillDeliveryMode = "nativeCommand" | "nativeSkill" | "piSkill" | "sessionPrompt";

export interface BundledSkillDelivery {
  portable: boolean;
  modes: SkillDeliveryMode[];
  requiresCcpanesMcp: boolean;
}

/** CC-Panes 自带、启动会话时挂载的内置 skill（只读展示；开关走启动档策略） */
export interface BundledSkill {
  name: string;
  /** SKILL.md frontmatter 原文（CLI 触发匹配用） */
  description?: string | null;
  /** 清单里的展示用双语介绍：`zh-CN` / `en` */
  descriptions?: Record<string, string>;
  delivery?: BundledSkillDelivery;
}
