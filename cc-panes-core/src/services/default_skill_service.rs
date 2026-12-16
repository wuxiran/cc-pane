//! CC-Panes 内置 Skill 的应用内物化 + 旧全局注入的一次性回收。
//!
//! **所有权边界**：内置 skill 只写 CC-Panes 自己的数据目录
//! （`<data_dir>/skills/builtin`，见 `AppPaths::builtin_skills_dir`），
//! 各 CLI 在**启动时按会话挂载**指过去：
//! - Claude Code：`--plugin-dir <builtin_root>`（该目录本身是一个合法插件）
//! - Codex：逐个技能链接进启动目录的 `.agents/skills/<name>`（`cc_cli_adapters::project_skills`，
//!   docs/110 §7 #1：`-c skills.config` 在 codex 0.169.0 加载不了外部目录）
//!
//! 用户的 `~/.claude` / `~/.codex` **零写入**。
//!
//! 0.12.5 之前的版本会把 25 个 skill 直接写进用户的 CLI Home（`~/.codex/skills/`、
//! `~/.claude/skills/`、`~/.claude/commands/ccpanes/`，共 75 个文件），
//! 并按 `ccpanes-` 前缀删除目录——这会误删用户自建的同前缀 skill。
//! `cleanup_legacy_injected_once` 负责一次性回收这些残留，且
//! **只删内容哈希能证明是我们历史发布物的文件**：用户手改过的、自建的一律保留。

use crate::utils::atomic_file;
use cc_cli_adapters::{CliToolRegistry, SkillDeliveryMode};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use tracing::{info, warn};

pub(crate) const BUNDLED_NAMESPACE: &str = "ccpanes";
pub(crate) const VERSION_FILE_NAME: &str = ".ccpanes-default-skills-version";
const CODEX_SKILL_FILE_NAME: &str = "SKILL.md";
const CURRENT_MANIFEST_SCHEMA_VERSION: u32 = 2;

/// 随包分发的历史发布物 SHA-256 清单（模板目录内）。缺失时退化为「只删空目录」，
/// 绝不退化为按前缀批量删——那正是本次要修的缺陷。
const LEGACY_HASH_FILE_NAME: &str = "legacy-skill-hashes.json";

/// 迁移幂等标记，写在 `<data_dir>/skills/` 下。存在即表示回收已跑过。
pub const LEGACY_CLEANUP_REPORT_FILE_NAME: &str = "legacy-global-skill-cleanup-v1.json";

/// managed bundle 内存放各 skill 的子目录。
/// Claude 插件约定为 `<plugin_root>/skills/<name>/SKILL.md`，Codex 项目
/// `.agents/skills/<name>` 的链接直接指向 `<plugin_root>/skills/<name>`，两者共用同一份内容。
pub const MANAGED_SKILLS_SUBDIR: &str = "skills";
const CLAUDE_PLUGIN_DIR: &str = ".claude-plugin";
const CLAUDE_PLUGIN_MANIFEST: &str = "plugin.json";

/// Skill 清单文件
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SkillManifest {
    #[serde(default = "default_manifest_schema_version")]
    schema_version: u32,
    namespace: String,
    #[serde(default)]
    variables: HashMap<String, String>,
    skills: Vec<SkillEntry>,
}

/// 单个 Skill 条目
#[derive(Debug, Deserialize)]
struct SkillEntry {
    name: String,
    file: String,
    #[serde(default)]
    delivery: BundledSkillDelivery,
    /// 只在某个设置打开时才物化（如 `performance.heavyGateEnabled`，见 docs/107 交付形态：
    /// 门禁关着的用户根本看不到这个 skill）。缺省 = 无条件。键名由 [`SkillGateContext`] 解释。
    #[serde(default, rename = "requiresSetting")]
    requires_setting: Option<String>,
    /// UI 展示用的多语言简介（locale → 文案）。frontmatter `description` 是 CLI 触发匹配用的原文，
    /// 不在这里改；翻译层只放清单里，不进物化出去的 SKILL.md。
    #[serde(default)]
    descriptions: BTreeMap<String, String>,
}

/// 物化时的设置门：条目声明了 `requiresSetting` 的，只有该键在 `enabled_settings` 里才渲染。
///
/// 键是稳定字符串而非 `AppSettings` 字段引用，这样 manifest 可以独立于 Rust 结构演进；
/// 映射在 [`SkillGateContext::from_app_settings`] 一处维护。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillGateContext {
    pub enabled_settings: HashSet<String>,
}

impl SkillGateContext {
    /// 设置 → 性能 → 重负载门禁。
    pub const HEAVY_GATE_SETTING: &'static str = "performance.heavyGateEnabled";

    pub fn from_app_settings(settings: &crate::models::settings::AppSettings) -> Self {
        let mut enabled_settings = HashSet::new();
        if settings.performance.heavy_gate_enabled {
            enabled_settings.insert(Self::HEAVY_GATE_SETTING.to_string());
        }
        Self { enabled_settings }
    }

    pub fn with_enabled<I, S>(keys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            enabled_settings: keys.into_iter().map(Into::into).collect(),
        }
    }

    fn allows(&self, entry: &SkillEntry) -> bool {
        entry
            .requires_setting
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .is_none_or(|key| self.enabled_settings.contains(key))
    }
}

impl SkillEntry {
    fn supports_delivery_mode(&self, mode: SkillDeliveryMode) -> bool {
        match mode {
            // Pi has no CC-Panes MCP transport. Legacy entries can assume one,
            // so only an explicit, MCP-independent Pi delivery is permitted.
            SkillDeliveryMode::PiSkill => {
                self.delivery.portable
                    && !self.delivery.requires_ccpanes_mcp
                    && self.delivery.modes.contains(&SkillDeliveryMode::PiSkill)
            }
            _ => !self.delivery.portable || self.delivery.modes.contains(&mode),
        }
    }
}

/// Cross-CLI delivery metadata introduced by bundled Skill manifest v2.
///
/// Missing metadata deliberately means legacy behavior, preserving v1 manifests
/// and CLI-specific Skills unchanged.
#[derive(Debug, Clone, serde::Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct BundledSkillDelivery {
    #[serde(default)]
    pub portable: bool,
    #[serde(default)]
    pub modes: Vec<SkillDeliveryMode>,
    #[serde(default)]
    pub requires_ccpanes_mcp: bool,
}

/// 历史发布物哈希清单
#[derive(Debug, Default, Deserialize)]
struct LegacySkillHashes {
    #[serde(default)]
    sha256: Vec<String>,
}

/// 内置 skill 的只读展示信息（供资源中心 / 命令返回）
#[derive(Debug, Clone, serde::Serialize)]
pub struct BundledSkillInfo {
    pub name: String,
    /// frontmatter 原文（CLI 实际看到的触发描述）
    pub description: Option<String>,
    /// 清单里的多语言简介，键为 `zh-CN` / `en`
    pub descriptions: BTreeMap<String, String>,
    pub delivery: BundledSkillDelivery,
}

#[derive(Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DefaultSkillCleanupReport {
    pub removed: Vec<PathBuf>,
    /// 命中「我们的命名空间」但**内容哈希对不上**的文件——用户手改过或自建，
    /// 一律保留并记账，便于事后向用户解释「为什么这几个还在」。
    pub preserved: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
}

impl DefaultSkillCleanupReport {
    fn merge(&mut self, other: DefaultSkillCleanupReport) {
        self.removed.extend(other.removed);
        self.preserved.extend(other.preserved);
        self.failed.extend(other.failed);
    }

    fn normalize(&mut self) {
        self.removed.sort();
        self.removed.dedup();
        self.preserved.sort();
        self.preserved.dedup();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RenderedSkill {
    dir_name: String,
    skill_md: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RenderedBundle {
    namespace: String,
    skills: Vec<RenderedSkill>,
}

/// 默认 Skill 物化服务
pub struct DefaultSkillService {
    /// 模板所在目录（来自 Tauri 资源目录）
    templates_dir: PathBuf,
}

impl DefaultSkillService {
    /// 创建服务实例
    ///
    /// `templates_dir` 指向包含 `manifest.json` 和 `.md` 模板的目录
    pub fn new(templates_dir: PathBuf) -> Self {
        Self { templates_dir }
    }

    /// 列出内置 skill（供「资源中心」只读展示）。读取 manifest 的 name，
    /// 并尽力从各模板 YAML frontmatter 的 `description:` 解析一句简介（缺失则为 None）。
    pub fn list_bundled(&self) -> Vec<BundledSkillInfo> {
        let manifest_path = self.templates_dir.join("manifest.json");
        let manifest = match Self::load_manifest(&manifest_path) {
            Some(m) => m,
            None => return Vec::new(),
        };
        manifest
            .skills
            .iter()
            .map(|s| {
                let description = std::fs::read_to_string(self.templates_dir.join(&s.file))
                    .ok()
                    // 先做 {{app_name}} 等变量替换，否则描述里会残留占位符。
                    .map(|c| Self::replace_variables(&c, &manifest.variables))
                    .and_then(|c| Self::parse_frontmatter_description(&c));
                let descriptions = s
                    .descriptions
                    .iter()
                    .map(|(locale, text)| {
                        (
                            locale.clone(),
                            Self::replace_variables(text, &manifest.variables),
                        )
                    })
                    .collect();
                BundledSkillInfo {
                    name: s.name.clone(),
                    description,
                    descriptions,
                    delivery: s.delivery.clone(),
                }
            })
            .collect()
    }

    /// Render selected portable bundled Skills for a CLI that accepts only a
    /// session-level prompt. Native command/Skill delivery remains preferred
    /// whenever an adapter supports it.
    pub fn portable_session_prompt(
        &self,
        selected_skill_names: &[String],
        ccpanes_mcp_available: bool,
    ) -> Option<String> {
        let manifest_path = self.templates_dir.join("manifest.json");
        let manifest = Self::load_manifest(&manifest_path)?;
        let mut rendered = Vec::new();
        let mut seen = HashSet::new();

        for name in selected_skill_names {
            let name = name.trim();
            if name.is_empty() || !seen.insert(name) {
                continue;
            }
            let Some(skill) = manifest
                .skills
                .iter()
                .find(|skill| skill.name.as_str() == name)
            else {
                continue;
            };
            if !skill.delivery.portable
                || !skill
                    .delivery
                    .modes
                    .contains(&SkillDeliveryMode::SessionPrompt)
                || (skill.delivery.requires_ccpanes_mcp && !ccpanes_mcp_available)
            {
                continue;
            }

            let template_path = self.templates_dir.join(&skill.file);
            let template = match std::fs::read_to_string(&template_path) {
                Ok(content) => content,
                Err(error) => {
                    warn!(
                        "[default_skill] Failed to read session-prompt template {}: {}",
                        template_path.display(),
                        error
                    );
                    continue;
                }
            };
            let content = Self::replace_variables(&template, &manifest.variables);
            let body = Self::strip_frontmatter(&content);
            if !body.trim().is_empty() {
                rendered.push((skill.name.as_str(), body));
            }
        }

        if rendered.is_empty() {
            return None;
        }

        let mut prompt = String::from(
            "<ccpanes-portable-skills>\n\
             The following CC-Panes portable Skills are selected for this session. \
             Follow them when relevant to the user's request.\n",
        );
        for (name, body) in rendered {
            prompt.push_str("\n## ccpanes-");
            prompt.push_str(name);
            prompt.push('\n');
            prompt.push_str(body.trim());
            prompt.push('\n');
        }
        prompt.push_str("</ccpanes-portable-skills>");
        Some(prompt)
    }

    /// 从 markdown 顶部 `--- ... ---` frontmatter 里取 `description:` 值（CRLF 安全）。
    fn parse_frontmatter_description(content: &str) -> Option<String> {
        let trimmed = content.trim_start_matches('\u{feff}');
        let mut lines = trimmed.lines();
        if lines.next().map(|l| l.trim()) != Some("---") {
            return None;
        }
        for line in lines {
            let t = line.trim();
            if t == "---" {
                break;
            }
            if let Some(rest) = t.strip_prefix("description:") {
                let v = rest.trim().trim_matches('"').trim_matches('\'').trim();
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
        None
    }

    fn strip_frontmatter(content: &str) -> String {
        let trimmed = content.trim_start_matches('\u{feff}');
        let mut lines = trimmed.lines();
        if lines.next().map(|line| line.trim()) != Some("---") {
            return trimmed.to_string();
        }
        for line in lines.by_ref() {
            if line.trim() == "---" {
                return lines.collect::<Vec<_>>().join("\n");
            }
        }
        trimmed.to_string()
    }

    // ---------------------------------------------------------------------
    // 物化：只写 CC-Panes 自己的目录
    // ---------------------------------------------------------------------

    /// 把内置 skill 物化到 CC-Panes managed 根目录，并使该目录成为一个
    /// **合法的 Claude 插件**（含 `.claude-plugin/plugin.json`），
    /// 从而同时满足 Claude 的 `--plugin-dir` 与 Codex 的项目 `.agents/skills` 链接。
    ///
    /// 返回写入的 SKILL.md 路径列表。
    pub fn materialize_managed_bundle(
        &self,
        target_root: &Path,
        app_version: &str,
    ) -> Result<Vec<PathBuf>, String> {
        self.materialize_managed_bundle_gated(
            target_root,
            app_version,
            &SkillGateContext::default(),
        )
    }

    /// 同上，但带设置门：声明了 `requiresSetting` 的条目只在对应设置打开时物化；
    /// 关掉后再物化会把它的目录当 stale 清掉——skill 目录随开关出现 / 消失，无需重启。
    pub fn materialize_managed_bundle_gated(
        &self,
        target_root: &Path,
        app_version: &str,
        gate: &SkillGateContext,
    ) -> Result<Vec<PathBuf>, String> {
        let manifest = Self::load_manifest(&self.templates_dir.join("manifest.json"))
            .ok_or_else(|| "bundled skill manifest is unavailable".to_string())?;
        let rendered = self
            .render_bundle(&manifest, SkillDeliveryMode::NativeSkill, gate)
            .ok_or_else(|| "bundled skills could not be rendered".to_string())?;

        let skills_root = target_root.join(MANAGED_SKILLS_SUBDIR);
        std::fs::create_dir_all(&skills_root).map_err(|error| {
            format!(
                "failed to create managed skill directory {}: {error}",
                skills_root.display()
            )
        })?;

        // 先清掉本版本已下架的 skill 目录。这里的删除依据是「managed 根目录归我们所有」，
        // 与用户 CLI Home 的清理是两回事——那边必须走哈希白名单。
        Self::cleanup_stale_managed_dirs(&skills_root, &rendered)?;

        let mut written = Vec::with_capacity(rendered.skills.len());
        for skill in &rendered.skills {
            let skill_path = skills_root
                .join(&skill.dir_name)
                .join(CODEX_SKILL_FILE_NAME);
            atomic_file::write_atomic(&skill_path, &skill.skill_md).map_err(|error| {
                format!(
                    "failed to write managed skill {}: {error}",
                    skill_path.display()
                )
            })?;
            written.push(skill_path);
        }

        Self::write_claude_plugin_manifest(target_root, &rendered.namespace, app_version)?;

        // 版本戳写两处，两处各有消费方，值同源不会漂移：
        // - 插件根：本 bundle 的规范标记
        // - skills/ 子目录：WSL 同步的 `collect_wsl_codex_source_dirs` 以「源根必须有
        //   版本戳」为前置校验，而它的源根就是这个 skills/ 目录
        atomic_file::write_atomic(&target_root.join(VERSION_FILE_NAME), app_version)
            .map_err(|error| format!("failed to write managed skill version stamp: {error}"))?;
        atomic_file::write_atomic(&skills_root.join(VERSION_FILE_NAME), app_version)
            .map_err(|error| format!("failed to write managed skills version stamp: {error}"))?;

        info!(
            root = %target_root.display(),
            count = written.len(),
            version = app_version,
            "materialized CC-Panes managed skills"
        );
        Ok(written)
    }

    /// 写 Claude 插件清单。格式对齐官方插件（`name` / `description` / `author`），
    /// skill 由 Claude 从 `<root>/skills/` 自动发现，无需在清单里逐条列出。
    fn write_claude_plugin_manifest(
        target_root: &Path,
        namespace: &str,
        app_version: &str,
    ) -> Result<(), String> {
        let manifest = serde_json::json!({
            "name": namespace,
            "version": app_version,
            "description": "CC-Panes bundled skills for multi-instance CLI orchestration",
            "author": { "name": "CC-Panes" },
        });
        let payload = serde_json::to_vec_pretty(&manifest)
            .map_err(|error| format!("failed to serialize plugin manifest: {error}"))?;
        let path = target_root
            .join(CLAUDE_PLUGIN_DIR)
            .join(CLAUDE_PLUGIN_MANIFEST);
        atomic_file::write_atomic(&path, &payload)
            .map_err(|error| format!("failed to write {}: {error}", path.display()))
    }

    /// 删除 managed skills 根目录下不在本版 manifest 中的 skill 目录。
    ///
    /// 该目录完全由 CC-Panes 拥有，用户不应在此放东西，故按「不在期望集即删」处理是安全的。
    /// **注意这条判据只适用于 managed 根**——对用户 CLI Home 用同样判据正是历史缺陷。
    fn cleanup_stale_managed_dirs(
        skills_root: &Path,
        rendered: &RenderedBundle,
    ) -> Result<(), String> {
        let expected: HashSet<&str> = rendered
            .skills
            .iter()
            .map(|skill| skill.dir_name.as_str())
            .collect();
        let entries = match std::fs::read_dir(skills_root) {
            Ok(entries) => entries,
            Err(_) => return Ok(()),
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if expected.contains(name) {
                continue;
            }
            if let Err(error) = std::fs::remove_dir_all(&path) {
                warn!(
                    "[default_skill] Failed to remove stale managed skill dir {}: {}",
                    path.display(),
                    error
                );
            } else {
                info!("[default_skill] Removed stale managed skill dir: {}", name);
            }
        }
        Ok(())
    }

    // ---------------------------------------------------------------------
    // 旧全局注入的一次性回收（哈希白名单）
    // ---------------------------------------------------------------------

    /// 首次迁移旧版全局注入，并把完整结果作为幂等标记写入 CC-Panes 数据目录。
    /// 标记文件已存在则直接返回 `Ok(None)`，不再触碰磁盘。
    pub fn cleanup_legacy_injected_once(
        &self,
        registry: &CliToolRegistry,
        report_path: &Path,
    ) -> Result<Option<DefaultSkillCleanupReport>, String> {
        if report_path.is_file() {
            return Ok(None);
        }
        let command_roots = registry
            .global_commands_dirs()
            .into_iter()
            .map(|(_, path)| path)
            .collect::<Vec<_>>();
        let skill_roots = registry
            .global_skills_dirs()
            .into_iter()
            .map(|(_, path)| path)
            .collect::<Vec<_>>();
        let report = self.cleanup_legacy_injected_roots(&command_roots, &skill_roots);
        Self::write_cleanup_report(report_path, &report)?;
        Ok(Some(report))
    }

    pub(crate) fn cleanup_legacy_injected_roots(
        &self,
        command_roots: &[PathBuf],
        skill_roots: &[PathBuf],
    ) -> DefaultSkillCleanupReport {
        let known_hashes = self.known_published_hashes();
        let mut report = DefaultSkillCleanupReport::default();
        for root in command_roots {
            report.merge(Self::cleanup_legacy_command_root(root, &known_hashes));
        }
        for root in skill_roots {
            report.merge(Self::cleanup_legacy_skill_root(root, &known_hashes));
        }
        report.normalize();
        report
    }

    fn write_cleanup_report(
        report_path: &Path,
        report: &DefaultSkillCleanupReport,
    ) -> Result<(), String> {
        let payload = serde_json::to_vec_pretty(report)
            .map_err(|error| format!("failed to serialize legacy skill cleanup report: {error}"))?;
        atomic_file::write_atomic(report_path, &payload).map_err(|error| {
            format!(
                "failed to write legacy skill cleanup report {}: {error}",
                report_path.display()
            )
        })
    }

    /// 回收 `~/.claude/commands/ccpanes/`：逐个 `.md` 比对哈希，命中才删。
    fn cleanup_legacy_command_root(
        commands_root: &Path,
        known_hashes: &HashSet<String>,
    ) -> DefaultSkillCleanupReport {
        let mut report = DefaultSkillCleanupReport::default();
        let target = commands_root.join(BUNDLED_NAMESPACE);
        if !target.is_dir() {
            return report;
        }
        let entries = match std::fs::read_dir(&target) {
            Ok(entries) => entries,
            Err(error) => {
                report.failed.push((target, error.to_string()));
                return report;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_version_stamp =
                path.file_name().and_then(|name| name.to_str()) == Some(VERSION_FILE_NAME);
            if is_version_stamp {
                Self::remove_file(&path, &mut report);
                continue;
            }
            if !path.is_file() || path.extension().and_then(|ext| ext.to_str()) != Some("md") {
                report.preserved.push(path);
                continue;
            }
            if Self::path_has_known_hash(&path, known_hashes) {
                Self::remove_file(&path, &mut report);
            } else {
                report.preserved.push(path);
            }
        }
        // 只在目录被清空后才删目录本身；用户自己的文件还在就保留整个目录。
        Self::remove_dir_if_empty(&target, &mut report);
        report.normalize();
        report
    }

    /// 回收 `~/.codex/skills/` 与 `~/.claude/skills/` 下的 `ccpanes-*` 目录。
    ///
    /// 三重保护，缺一不可：
    /// 1. 目录名必须是我们的命名空间前缀；
    /// 2. 目录里除 `SKILL.md` 外不能有别的东西（用户加了 assets 就说明他在用）；
    /// 3. `SKILL.md` 的内容哈希必须命中历史发布物清单。
    fn cleanup_legacy_skill_root(
        skills_root: &Path,
        known_hashes: &HashSet<String>,
    ) -> DefaultSkillCleanupReport {
        let mut report = DefaultSkillCleanupReport::default();
        if !skills_root.is_dir() {
            return report;
        }
        let prefix = format!("{BUNDLED_NAMESPACE}-");
        let entries = match std::fs::read_dir(skills_root) {
            Ok(entries) => entries,
            Err(error) => {
                report
                    .failed
                    .push((skills_root.to_path_buf(), error.to_string()));
                return report;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let owned_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(|name| name.starts_with(&prefix))
                .unwrap_or(false);
            if !owned_name || !path.is_dir() {
                continue;
            }
            let skill_path = path.join(CODEX_SKILL_FILE_NAME);
            if Self::dir_contains_only_skill_file(&path)
                && Self::path_has_known_hash(&skill_path, known_hashes)
            {
                match std::fs::remove_dir_all(&path) {
                    Ok(()) => report.removed.push(path),
                    Err(error) => report.failed.push((path, error.to_string())),
                }
            } else {
                report.preserved.push(path);
            }
        }
        let version_path = skills_root.join(VERSION_FILE_NAME);
        if version_path.is_file() {
            Self::remove_file(&version_path, &mut report);
        }
        report.normalize();
        report
    }

    /// 读取随包分发的历史发布物哈希清单。清单缺失时返回空集——
    /// 结果是「什么都不删、全部 preserved」，这是安全的降级方向。
    fn known_published_hashes(&self) -> HashSet<String> {
        let path = self.templates_dir.join(LEGACY_HASH_FILE_NAME);
        let Ok(content) = std::fs::read_to_string(&path) else {
            warn!(
                "[default_skill] legacy hash manifest missing at {}; legacy cleanup will preserve everything",
                path.display()
            );
            return HashSet::new();
        };
        match serde_json::from_str::<LegacySkillHashes>(&content) {
            Ok(parsed) => parsed
                .sha256
                .into_iter()
                .map(|hash| hash.trim().to_ascii_lowercase())
                .filter(|hash| !hash.is_empty())
                .collect(),
            Err(error) => {
                warn!("[default_skill] invalid legacy hash manifest: {}", error);
                HashSet::new()
            }
        }
    }

    /// Publish explicitly Pi-compatible bundled Skills into one Pi agent state
    /// root, such as the directory supplied through `PI_CODING_AGENT_DIR`.
    ///
    /// The target is always `<agent_root>/skills`; callers must not pass a
    /// user's shared `~/.pi/agent/skills` directory. Pi entries are rendered
    /// directly from the bundled manifest/templates and deliberately retain
    /// every existing directory in the target Skills root.
    pub fn inject_pi_skills_to_agent_root(&self, agent_root: &Path, app_version: &str) {
        let rendered = match self.render_explicit_pi_skill_bundle() {
            Some(bundle) => bundle,
            None => return,
        };
        let target_root = agent_root.join("skills");
        self.inject_pi_skills_for_tool("pi-managed", &target_root, &rendered, app_version);
    }

    fn path_has_known_hash(path: &Path, known_hashes: &HashSet<String>) -> bool {
        if known_hashes.is_empty() {
            return false;
        }
        let Ok(bytes) = std::fs::read(path) else {
            return false;
        };
        // CRLF 归一后再比：Windows 上历史写入可能带 \r\n，内容其实一致。
        let normalized = Self::normalize_newlines(&bytes);
        known_hashes.contains(&Self::sha256_hex(&normalized))
            || known_hashes.contains(&Self::sha256_hex(&bytes))
    }

    fn normalize_newlines(bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(bytes.len());
        let mut index = 0usize;
        while index < bytes.len() {
            if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
                index += 1;
                continue;
            }
            out.push(bytes[index]);
            index += 1;
        }
        out
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        format!("{:x}", hasher.finalize())
    }

    fn dir_contains_only_skill_file(dir: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        let mut seen_skill = false;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path.file_name().and_then(|name| name.to_str()) == Some(CODEX_SKILL_FILE_NAME)
            {
                seen_skill = true;
                continue;
            }
            return false;
        }
        seen_skill
    }

    fn remove_file(path: &Path, report: &mut DefaultSkillCleanupReport) {
        match std::fs::remove_file(path) {
            Ok(()) => report.removed.push(path.to_path_buf()),
            Err(error) => report.failed.push((path.to_path_buf(), error.to_string())),
        }
    }

    fn remove_dir_if_empty(dir: &Path, report: &mut DefaultSkillCleanupReport) {
        let is_empty = std::fs::read_dir(dir)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(false);
        if !is_empty {
            report.preserved.push(dir.to_path_buf());
            return;
        }
        match std::fs::remove_dir(dir) {
            Ok(()) => report.removed.push(dir.to_path_buf()),
            Err(error) => report.failed.push((dir.to_path_buf(), error.to_string())),
        }
    }

    // ---------------------------------------------------------------------
    // 卸载清理（用户显式发起，沿用命名空间口径）
    // ---------------------------------------------------------------------

    /// 卸载时回收旧版本写入用户 CLI Home 的残留。
    ///
    /// 与 `cleanup_legacy_injected_*` 的区别：卸载是**用户显式发起**的，
    /// 目的是「把 CC-Panes 的东西全部拿走」，故按命名空间回收；
    /// 迁移期的自动清理则必须走哈希白名单，不能碰用户改过的文件。
    pub fn cleanup_injected(registry: &CliToolRegistry) -> DefaultSkillCleanupReport {
        let mut report = DefaultSkillCleanupReport::default();

        for (_, commands_root) in registry.global_commands_dirs() {
            let target = commands_root.join(BUNDLED_NAMESPACE);
            if !target.exists() {
                continue;
            }
            match std::fs::remove_dir_all(&target) {
                Ok(()) => report.removed.push(target),
                Err(error) => report.failed.push((target, error.to_string())),
            }
        }

        for (tool_id, skills_root) in registry.global_skills_dirs() {
            if !should_cleanup_skill_root(registry, &tool_id) {
                // Pi shares this root with user-owned Agent Skills. Unlike the
                // native CLI roots, a ccpanes-* directory name alone is not an
                // ownership proof, so uninstall must not recursively remove it.
                continue;
            }
            match Self::cleanup_injected_skill_dirs(&skills_root) {
                Ok(paths) => report.removed.extend(paths),
                Err(error) => report.failed.push((skills_root, error.to_string())),
            }
        }

        report
    }

    // pub(crate)：WSL 卸载清理（uninstall_cleanup_service）对发行版内的
    // ~/.codex/skills 走同一套命名空间回收口径
    pub(crate) fn cleanup_injected_skill_dirs(target_root: &Path) -> std::io::Result<Vec<PathBuf>> {
        let mut removed = Vec::new();
        if !target_root.exists() {
            return Ok(removed);
        }

        let prefix = format!("{BUNDLED_NAMESPACE}-");
        for entry in std::fs::read_dir(target_root)? {
            let entry = entry?;
            let path = entry.path();
            let owned = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(|name| name.starts_with(&prefix))
                .unwrap_or(false);
            if owned && path.is_dir() {
                std::fs::remove_dir_all(&path)?;
                removed.push(path);
            }
        }

        let version_path = target_root.join(VERSION_FILE_NAME);
        if version_path.is_file() {
            std::fs::remove_file(&version_path)?;
            removed.push(version_path);
        }
        Ok(removed)
    }

    // ---------------------------------------------------------------------
    // 渲染
    // ---------------------------------------------------------------------

    /// 加载 manifest.json
    fn load_manifest(path: &Path) -> Option<SkillManifest> {
        let content = match std::fs::read_to_string(path) {
            Ok(c) => c,
            Err(e) => {
                warn!(
                    "[default_skill] Failed to read manifest {}: {}",
                    path.display(),
                    e
                );
                return None;
            }
        };
        match serde_json::from_str::<SkillManifest>(&content) {
            Ok(manifest)
                if (1..=CURRENT_MANIFEST_SCHEMA_VERSION).contains(&manifest.schema_version) =>
            {
                Some(manifest)
            }
            Ok(manifest) => {
                warn!(
                    "[default_skill] Unsupported manifest schema version {} (supported: 1..={})",
                    manifest.schema_version, CURRENT_MANIFEST_SCHEMA_VERSION
                );
                None
            }
            Err(e) => {
                warn!("[default_skill] Invalid manifest JSON: {}", e);
                None
            }
        }
    }

    fn render_bundle(
        &self,
        manifest: &SkillManifest,
        delivery_mode: SkillDeliveryMode,
        gate: &SkillGateContext,
    ) -> Option<RenderedBundle> {
        if manifest.namespace != BUNDLED_NAMESPACE {
            warn!(
                "[default_skill] Unexpected bundled namespace '{}' in manifest, using '{}'",
                manifest.namespace, BUNDLED_NAMESPACE
            );
        }
        let namespace = BUNDLED_NAMESPACE.to_string();
        let mut skills = Vec::with_capacity(manifest.skills.len());

        for skill in &manifest.skills {
            if !skill.supports_delivery_mode(delivery_mode) || !gate.allows(skill) {
                continue;
            }
            let template_path = self.templates_dir.join(&skill.file);
            let template = match std::fs::read_to_string(&template_path) {
                Ok(content) => content,
                Err(error) => {
                    warn!(
                        "[default_skill] Failed to read template {}: {}",
                        template_path.display(),
                        error
                    );
                    return None;
                }
            };
            let content = Self::replace_variables(&template, &manifest.variables);
            skills.push(RenderedSkill {
                dir_name: Self::build_codex_skill_dir_name(&namespace, &skill.name),
                skill_md: Self::build_codex_skill_markdown(&namespace, &skill.name, &content),
            });
        }

        Some(RenderedBundle { namespace, skills })
    }

    fn render_explicit_pi_skill_bundle(&self) -> Option<RenderedBundle> {
        let manifest = Self::load_manifest(&self.templates_dir.join("manifest.json"))?;
        // Pi 只装无条件的 portable skill；设置门控的（门禁）走 ctl，Pi 没有会话级重物化。
        let rendered = self.render_bundle(
            &manifest,
            SkillDeliveryMode::PiSkill,
            &SkillGateContext::default(),
        )?;
        if rendered.skills.is_empty() {
            info!("[default_skill] No explicitly Pi-compatible bundled skills to publish");
            return None;
        }
        Some(rendered)
    }

    fn inject_pi_skills_for_tool(
        &self,
        tool_id: &str,
        target_root: &Path,
        rendered: &RenderedBundle,
        app_version: &str,
    ) {
        // Pi receives an isolated agent root for managed sessions. Upsert only
        // the explicitly Pi-compatible entries so sibling user Skills survive.
        let mut success_count = 0usize;
        for skill in &rendered.skills {
            let skill_path = target_root
                .join(&skill.dir_name)
                .join(CODEX_SKILL_FILE_NAME);
            match atomic_file::write_atomic(&skill_path, &skill.skill_md) {
                Ok(()) => success_count += 1,
                Err(error) => warn!(
                    "[default_skill] Failed to write Pi skill {}: {}",
                    skill_path.display(),
                    error
                ),
            }
        }

        if success_count == rendered.skills.len() {
            if let Err(error) =
                atomic_file::write_atomic(&target_root.join(VERSION_FILE_NAME), app_version)
            {
                warn!(
                    "[default_skill] Failed to write Pi skill version stamp: {}",
                    error
                );
            }
        } else {
            warn!(
                "[default_skill] Only {}/{} Pi skills succeeded for {}",
                success_count,
                rendered.skills.len(),
                tool_id
            );
        }
    }

    fn build_codex_skill_dir_name(namespace: &str, skill_name: &str) -> String {
        format!("{}-{}", namespace, skill_name)
    }

    fn build_codex_skill_markdown(namespace: &str, skill_name: &str, content: &str) -> String {
        let trimmed = content.trim_start();
        if trimmed.starts_with("---\n") || trimmed.starts_with("---\r\n") {
            let mut out = trimmed.trim_end().to_string();
            out.push('\n');
            return out;
        }
        let dir_name = Self::build_codex_skill_dir_name(namespace, skill_name);
        let title = Self::extract_primary_title(content, skill_name);
        let description = format!("CC-Panes bundled skill: {}", title);
        format!(
            "---\nname: {}\ndescription: {}\n---\n\n{}\n",
            Self::yaml_single_quote(&dir_name),
            Self::yaml_single_quote(&description),
            content.trim()
        )
    }

    fn extract_primary_title(content: &str, fallback_name: &str) -> String {
        for line in content.lines() {
            let trimmed = line.trim();
            if let Some(title) = trimmed.strip_prefix("# ") {
                let title = title.trim();
                if !title.is_empty() {
                    return title.to_string();
                }
            }
        }
        fallback_name.replace('-', " ")
    }

    fn yaml_single_quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', "''"))
    }

    /// 替换模板中的 {{key}} 变量
    fn replace_variables(template: &str, variables: &HashMap<String, String>) -> String {
        let mut result = template.to_string();
        for (key, value) in variables {
            result = result.replace(&format!("{{{{{}}}}}", key), value);
        }
        result
    }
}

fn registry_supports_skill_delivery(
    registry: &CliToolRegistry,
    tool_id: &str,
    mode: SkillDeliveryMode,
) -> bool {
    registry
        .get(tool_id)
        .is_some_and(|adapter| adapter.skill_delivery_modes().contains(&mode))
}

fn should_cleanup_skill_root(registry: &CliToolRegistry, tool_id: &str) -> bool {
    !registry_supports_skill_delivery(registry, tool_id, SkillDeliveryMode::PiSkill)
}

fn default_manifest_schema_version() -> u32 {
    1
}

#[cfg(test)]
#[path = "default_skill_service_tests.rs"]
mod tests;
