//! Antigravity CLI（`agy`）的 MCP 注入：全局 `<gemini 目录>/config/mcp_config.json`。
//!
//! **agy 1.5.22 实测**（临时 HOME）：
//! - agy 不读工作区 `.agents/mcp_config.json`：在写了该文件的目录里 `agy mcp list` 仍是
//!   "No MCP servers configured."。它只读全局 `$HOME/.gemini/config/mcp_config.json`
//!   （`--gemini_dir <目录>` 时为 `<目录>/config/mcp_config.json`），由 `agy mcp add/remove/
//!   enable/disable` 维护。
//! - 文件形态：`{"mcpServers": {<name>: {...}}}`；stdio 为 `{command, args, env}`（`agy mcp add`
//!   还会写 `"disabled": false`），http 为 `{serverUrl, headers}`；`agy mcp disable` 加
//!   `"disabled": true`。与 [`crate::project_mcp_dialects::ANTIGRAVITY`] 的条目形态一致，渲染复用它。
//!
//! 契约（与项目级收据写入器同口径，只是文件在用户目录）：
//! - **所有权**：只增删改 CC-Panes 自己写过的条目。所有权收据放在 CC-Panes 数据目录
//!   `<data_dir>/cli-adapters/antigravity-global-mcp/<配置路径哈希>.json`，不往 `~/.gemini` 里
//!   塞额外文件。用户自己的条目一律不碰；与我们同名的用户条目跳过并 warn（不接管）。
//! - **每次启动镜像本次的有效集合**：收据里有、本次没有的条目移除（skip_mcp / 启动档收窄
//!   都能生效）。agy 只在启动时读配置，已在跑的会话不受影响。
//! - **会话结束不清理**：`ccpanes`（ctl stdio 代理，身份来自每个会话继承的 `CC_PANES_*`
//!   环境变量）和共享 MCP（本机桥 URL）都与会话无关，留在全局文件里对其他 agy 会话无害；
//!   在 CC-Panes 之外启动的 agy 也会看到它们（代理拿不到身份时只是连不上/匿名）。
//! - **用户关掉的保持关**：用户 `agy mcp disable ccpanes` 后，我们更新条目时保留
//!   `"disabled": true`。
//! - **不落身份 / token**：ccpanes 只走 ctl stdio 代理；代理不可用时本次不注入 ccpanes
//!   （全局文件被所有会话共享，写字面 token / launchId 会串号且长期残留）。
//! - **原子写**（0600 临时文件 + rename）；**损坏即停**（解析失败原样保留）；语义不变零写入；
//!   第一次往含用户内容的文件里写时留一份 `mcp_config.json.ccpanes-backup`（只建一次）。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{json, Value};
use tracing::{info, warn};

use crate::mcp_file_injection as receipts;
use crate::project_mcp::{self, CcpanesEntry, LaunchMcp};
use crate::project_mcp_dialects::ANTIGRAVITY;
use crate::CliAdapterContext;

const SERVERS_KEY: &str = "mcpServers";
const DISABLED_KEY: &str = "disabled";
const BACKUP_SUFFIX: &str = "ccpanes-backup";

/// agy 的数据目录：供应商登录账号的 `--gemini_dir` 优先，否则 `$HOME/.gemini`（agy 认 HOME）。
pub fn gemini_dir(provider: Option<&crate::CliProvider>) -> Option<PathBuf> {
    if let Some(dir) = crate::antigravity::gemini_dir_override(provider) {
        return Some(PathBuf::from(dir));
    }
    dirs::home_dir().map(|home| home.join(".gemini"))
}

/// `<gemini 目录>/config/mcp_config.json`
pub fn global_config_path(gemini_dir: &Path) -> PathBuf {
    gemini_dir.join("config").join("mcp_config.json")
}

/// 所有权收据：`<data_dir>/cli-adapters/antigravity-global-mcp/<fnv64(配置路径)>.json`。
pub fn receipt_path(data_dir: &Path, config_path: &Path) -> PathBuf {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in config_path.to_string_lossy().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    data_dir
        .join("cli-adapters")
        .join("antigravity-global-mcp")
        .join(format!("{hash:016x}.json"))
}

/// 用户级 MCP 读取（docs/124 discovery）：与注入是同一份全局文件，收据里的条目是我们写的，扣掉。
pub(crate) fn user_mcp_config(data_dir: &Path) -> Option<crate::discovery::UserMcpConfig> {
    let path = global_config_path(&gemini_dir(None)?);
    let managed = read_owned(&receipt_path(data_dir, &path));
    let mut config = crate::discovery::UserMcpConfig::new(vec![path], parse_user_mcp);
    config.managed = managed;
    Some(config)
}

/// 远程用 `serverUrl`（`url` 也认），只有 Streamable HTTP（antigravity.google/docs/mcp）。
fn parse_user_mcp(content: &str) -> Result<Vec<crate::discovery::UserMcpServer>, String> {
    use crate::discovery::{UserMcpDialect, UserMcpFormat};
    crate::discovery::parse_user_mcp(
        content,
        &UserMcpDialect {
            format: UserMcpFormat::Json,
            servers_keys: &[SERVERS_KEY],
            url_keys: &[("serverUrl", "http"), ("url", "http")],
            header_keys: &["headers"],
        },
    )
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct GlobalSyncOutcome {
    pub written: bool,
    pub injected: usize,
    pub removed: usize,
    /// desired 里与用户自有条目同名而被跳过的名字。
    pub foreign_collisions: Vec<String>,
    /// 本次留下的备份（第一次往含用户内容的文件里写时）。
    pub backup: Option<PathBuf>,
}

fn read_owned(receipt: &Path) -> BTreeSet<String> {
    receipts::read_receipt(receipt)
}

fn write_owned(receipt: &Path, config: &Path, names: &BTreeSet<String>) -> Result<()> {
    let body = json!({
        "configPath": config.to_string_lossy(),
        "servers": names.iter().cloned().collect::<Vec<_>>(),
    });
    crate::atomic_file::write_atomic(receipt, serde_json::to_string_pretty(&body)?)
        .with_context(|| format!("failed to write receipt {}", receipt.display()))
}

/// 把 desired 合并进全局配置（只动收据里的条目），见模块头的契约。
pub fn sync_global(
    config: &Path,
    receipt: &Path,
    desired: &BTreeMap<String, Value>,
) -> Result<GlobalSyncOutcome> {
    let owned = read_owned(receipt);
    if desired.is_empty() && owned.is_empty() {
        // 不要任何条目、也没有我们写过的：连读都不必
        return Ok(GlobalSyncOutcome::default());
    }
    let original_text = match fs::read_to_string(config) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).with_context(|| format!("read {}", config.display())),
    };
    // agy 自己写的空文件也按「没有内容」处理
    let parsed = match original_text.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(text) => match serde_json::from_str::<Value>(text) {
            Ok(value @ Value::Object(_)) => Some(value),
            Ok(_) | Err(_) => {
                warn!(file = %config.display(), "antigravity: global MCP config is not a JSON object, leaving it untouched");
                return Ok(GlobalSyncOutcome::default());
            }
        },
    };
    let mut doc = parsed.clone().unwrap_or_else(|| json!({}));
    if doc
        .get(SERVERS_KEY)
        .is_some_and(|servers| !servers.is_object())
    {
        warn!(file = %config.display(), "antigravity: mcpServers is not an object, leaving it untouched");
        return Ok(GlobalSyncOutcome::default());
    }

    let mut outcome = GlobalSyncOutcome::default();
    let servers = doc
        .as_object_mut()
        .expect("root checked above")
        .entry(SERVERS_KEY)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .expect("server table checked above");
    for name in &owned {
        match desired.get(name) {
            Some(value) => {
                let mut next = value.clone();
                let user_disabled = servers
                    .get(name)
                    .and_then(|entry| entry.get(DISABLED_KEY))
                    .and_then(Value::as_bool)
                    == Some(true);
                if user_disabled {
                    if let Some(entry) = next.as_object_mut() {
                        entry.insert(DISABLED_KEY.to_string(), json!(true));
                    }
                }
                if servers.get(name) != Some(&next) {
                    outcome.injected += 1;
                }
                servers.insert(name.clone(), next);
            }
            None => {
                if servers.remove(name).is_some() {
                    outcome.removed += 1;
                }
            }
        }
    }
    for (name, value) in desired {
        if owned.contains(name) {
            continue;
        }
        if servers.contains_key(name) {
            warn!(server = %name, "antigravity: global MCP name collides with a user-owned entry, leaving it untouched");
            outcome.foreign_collisions.push(name.clone());
            continue;
        }
        servers.insert(name.clone(), value.clone());
        outcome.injected += 1;
    }
    let has_user_content = parsed.as_ref().is_some_and(|value| {
        let object = value.as_object().expect("root checked above");
        object.keys().any(|key| key != SERVERS_KEY)
            || object
                .get(SERVERS_KEY)
                .and_then(Value::as_object)
                .is_some_and(|servers| servers.keys().any(|name| !owned.contains(name)))
    });

    let next_owned: BTreeSet<String> = desired
        .keys()
        .filter(|name| !outcome.foreign_collisions.contains(name))
        .cloned()
        .collect();
    let empty_doc = json!({ SERVERS_KEY: {} });
    let unchanged = match &parsed {
        Some(original) => original == &doc,
        // 文件不存在 / 为空：写一份空表没有意义
        None => doc == empty_doc,
    };
    if unchanged {
        if next_owned != owned {
            write_owned(receipt, config, &next_owned)?;
        }
        outcome.injected = 0;
        return Ok(outcome);
    }

    // 先把收据扩到「旧 ∪ 新」，再写配置：中途失败时下次仍认得自己写过的条目。
    let union: BTreeSet<String> = owned.union(&next_owned).cloned().collect();
    if union != owned {
        write_owned(receipt, config, &union)?;
    }
    if has_user_content && owned.is_empty() {
        let backup = config.with_extension(format!("json.{BACKUP_SUFFIX}"));
        if !backup.exists() {
            match fs::copy(config, &backup) {
                Ok(_) => outcome.backup = Some(backup),
                Err(error) => {
                    warn!(backup = %backup.display(), %error, "antigravity: failed to back up global MCP config (continuing)")
                }
            }
        }
    }
    let mut serialized = serde_json::to_string_pretty(&doc)?;
    serialized.push('\n');
    crate::atomic_file::write_atomic(config, serialized)
        .with_context(|| format!("write {}", config.display()))?;
    write_owned(receipt, config, &next_owned)?;
    outcome.written = true;
    Ok(outcome)
}

/// adapter 入口：渲染本次有效集合 → 合并进全局文件 → 顺手清掉旧版本写进项目的
/// `.agents/mcp_config.json`。任何失败只 warn，不阻断启动。
pub fn sync_for_launch(ctx: &CliAdapterContext) -> LaunchMcp {
    cleanup_legacy_project_files(ctx);
    let ccpanes = match project_mcp::ccpanes_proxy_or_http(ctx) {
        proxy @ CcpanesEntry::Proxy { .. } => proxy,
        CcpanesEntry::Http => {
            warn!(
                session_id = %ctx.session_id,
                "antigravity: ctl MCP proxy unavailable; ccpanes MCP is not written into the global agy config"
            );
            CcpanesEntry::None
        }
        CcpanesEntry::None => CcpanesEntry::None,
    };
    let rendered = project_mcp::render_for_launch(ctx, &ANTIGRAVITY, &ccpanes);
    if !rendered.skipped.is_empty() {
        warn!(servers = ?rendered.skipped, "antigravity: servers agy cannot consume were skipped");
    }
    if ctx.disable_unlisted_mcp_servers {
        warn!("antigravity: MCP isolation requested but agy has no per-launch disable channel; user-configured servers stay loaded");
    }
    let Some(dir) = gemini_dir(ctx.provider.as_ref()) else {
        warn!("antigravity: cannot resolve the agy data directory, MCP not injected");
        return LaunchMcp::default();
    };
    let config = global_config_path(&dir);
    let receipt = receipt_path(&ctx.data_dir, &config);
    match sync_global(&config, &receipt, &rendered.servers) {
        Ok(outcome) => {
            if outcome.written {
                info!(
                    file = %config.display(),
                    injected = outcome.injected,
                    removed = outcome.removed,
                    collisions = ?outcome.foreign_collisions,
                    "antigravity: global MCP config synced"
                );
            }
            let servers: Vec<String> = rendered
                .servers
                .keys()
                .filter(|name| !outcome.foreign_collisions.contains(name))
                .cloned()
                .collect();
            LaunchMcp {
                env: rendered.env,
                active: !servers.is_empty(),
                servers,
            }
        }
        Err(error) => {
            warn!(file = %config.display(), %error, "antigravity: failed to sync global MCP config");
            LaunchMcp::default()
        }
    }
}

/// 旧版本把 MCP 写进 `<项目 / 启动目录>/.agents/mcp_config.json`（agy 根本不读）。按收据清掉
/// 我们的条目；清完只剩空表就删文件、删只含我们条目的 `.bak`、删空的 `.agents/`。
/// 没有收据（不是我们写的）一律不碰。
pub fn cleanup_legacy_project_files(ctx: &CliAdapterContext) {
    let mut dirs = vec![ctx.project_path.trim().to_string()];
    let launch = ctx.launch_dir().to_string();
    if !dirs.contains(&launch) {
        dirs.push(launch);
    }
    for dir in dirs.iter().filter(|dir| !dir.is_empty()) {
        cleanup_legacy_project_file(Path::new(dir));
    }
}

pub fn cleanup_legacy_project_file(project: &Path) {
    let target = &ANTIGRAVITY.target;
    let receipt = receipts::receipt_path(project, target.cli_id);
    let owned = read_owned(&receipt);
    if owned.is_empty() {
        return;
    }
    if let Err(error) = crate::project_mcp_files::sync(target, project, &BTreeMap::new()) {
        warn!(project = %project.display(), %error, "antigravity: failed to clean legacy project MCP file");
        return;
    }
    let file = target.path(project);
    let only_ours = |path: &Path, allow_empty: bool| -> bool {
        let Ok(text) = fs::read_to_string(path) else {
            return false;
        };
        let Ok(Value::Object(root)) = serde_json::from_str::<Value>(&text) else {
            return false;
        };
        root.keys().all(|key| key == SERVERS_KEY)
            && root
                .get(SERVERS_KEY)
                .and_then(Value::as_object)
                .is_some_and(|servers| {
                    (allow_empty || !servers.is_empty())
                        && servers.keys().all(|name| owned.contains(name))
                })
    };
    let backup = file.with_extension("json.bak");
    if only_ours(&backup, true) {
        let _ = fs::remove_file(&backup);
    }
    let empty = fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        == Some(json!({ SERVERS_KEY: {} }));
    if empty && fs::remove_file(&file).is_ok() {
        if let Some(parent) = file.parent() {
            let _ = fs::remove_dir(parent); // 只在空目录时成功
        }
        let _ = fs::remove_file(&receipt);
        info!(project = %project.display(), "antigravity: removed legacy project .agents/mcp_config.json");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    fn desired(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
        pairs
            .iter()
            .map(|(name, value)| (name.to_string(), value.clone()))
            .collect()
    }

    fn ccpanes() -> Value {
        json!({ "command": "/opt/cc-panes-ctl", "args": ["mcp-proxy"] })
    }

    #[test]
    fn merge_preserves_user_entries_and_is_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let config = global_config_path(&temp.path().join(".gemini"));
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        let user = json!({ "command": "/bin/echo", "args": ["hi"], "disabled": false });
        fs::write(
            &config,
            serde_json::to_string(&json!({ "mcpServers": { "fs": user.clone() }, "other": 1 }))
                .unwrap(),
        )
        .unwrap();
        let receipt = receipt_path(&temp.path().join("data"), &config);
        let want = desired(&[
            ("ccpanes", ccpanes()),
            (
                "cc-memory",
                json!({ "serverUrl": "http://127.0.0.1:1/mcp" }),
            ),
        ]);

        let first = sync_global(&config, &receipt, &want).unwrap();
        assert!(first.written);
        assert_eq!(first.injected, 2);
        let doc = read(&config);
        assert_eq!(doc["mcpServers"]["fs"], user);
        assert_eq!(doc["other"], 1);
        assert_eq!(doc["mcpServers"]["ccpanes"], ccpanes());
        let backup = first
            .backup
            .expect("first write into a user file is backed up");
        assert!(read(&backup)["mcpServers"].get("ccpanes").is_none());
        assert_eq!(read(&receipt)["servers"], json!(["cc-memory", "ccpanes"]));

        let before = fs::read_to_string(&config).unwrap();
        let again = sync_global(&config, &receipt, &want).unwrap();
        assert!(!again.written);
        assert_eq!(again.injected, 0);
        assert!(again.backup.is_none());
        assert_eq!(fs::read_to_string(&config).unwrap(), before);
    }

    #[test]
    fn only_owned_entries_are_removed_and_user_collisions_are_skipped() {
        let temp = tempfile::tempdir().unwrap();
        let config = global_config_path(&temp.path().join("gem"));
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        let user_shared = json!({ "serverUrl": "https://mine.example/mcp" });
        fs::write(
            &config,
            serde_json::to_string(&json!({ "mcpServers": { "shared": user_shared.clone() } }))
                .unwrap(),
        )
        .unwrap();
        let receipt = receipt_path(&temp.path().join("data"), &config);
        let want = desired(&[
            ("ccpanes", ccpanes()),
            ("shared", json!({ "serverUrl": "http://127.0.0.1:2/mcp" })),
        ]);
        let outcome = sync_global(&config, &receipt, &want).unwrap();
        assert_eq!(outcome.foreign_collisions, vec!["shared".to_string()]);
        assert_eq!(read(&config)["mcpServers"]["shared"], user_shared);
        assert_eq!(read(&receipt)["servers"], json!(["ccpanes"]));

        // 用户手动 disable 了 ccpanes：我们更新时保持关闭
        let mut doc = read(&config);
        doc["mcpServers"]["ccpanes"]["disabled"] = json!(true);
        fs::write(&config, doc.to_string()).unwrap();
        sync_global(&config, &receipt, &want).unwrap();
        assert_eq!(read(&config)["mcpServers"]["ccpanes"]["disabled"], true);

        // 本次不要任何 MCP：只移除收据里的，用户的同名条目原样
        let outcome = sync_global(&config, &receipt, &BTreeMap::new()).unwrap();
        assert_eq!(outcome.removed, 1);
        let doc = read(&config);
        assert!(doc["mcpServers"].get("ccpanes").is_none());
        assert_eq!(doc["mcpServers"]["shared"], user_shared);
        assert_eq!(read(&receipt)["servers"], json!([]));
    }

    #[test]
    fn missing_or_empty_file_is_created_and_corrupt_file_is_left_alone() {
        let temp = tempfile::tempdir().unwrap();
        let config = global_config_path(&temp.path().join("gem"));
        let receipt = receipt_path(&temp.path().join("data"), &config);
        // 什么都不要、也没文件：不凭空建
        assert!(
            !sync_global(&config, &receipt, &BTreeMap::new())
                .unwrap()
                .written
        );
        assert!(!config.exists());

        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(&config, "").unwrap();
        let outcome = sync_global(&config, &receipt, &desired(&[("ccpanes", ccpanes())])).unwrap();
        assert!(outcome.written && outcome.backup.is_none());
        assert_eq!(read(&config)["mcpServers"]["ccpanes"], ccpanes());

        fs::write(&config, "{ not json").unwrap();
        let outcome = sync_global(&config, &receipt, &BTreeMap::new()).unwrap();
        assert!(!outcome.written);
        assert_eq!(fs::read_to_string(&config).unwrap(), "{ not json");
    }

    #[test]
    fn receipt_is_per_config_path() {
        let data = Path::new("/data");
        assert_ne!(
            receipt_path(data, Path::new("/a/config/mcp_config.json")),
            receipt_path(data, Path::new("/b/config/mcp_config.json"))
        );
    }
}
