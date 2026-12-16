//! 项目级 MCP 文件的落盘细节（docs/110 批 2）：JSON / TOML 同步、git 排除、会话租约。
//!
//! JSON 走 [`crate::mcp_file_injection::sync_project_mcp_json`]（omp / jcode 已验证过的收据
//! 流程）；TOML（Grok `.grok/config.toml`）在这里用 `toml_edit` 实现同一套契约：保留用户
//! 注释与格式、只动收据里的条目、同名用户条目跳过、解析失败原样保留、语义不变零写入。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use serde_json::{json, Value};
use toml_edit::{DocumentMut, InlineTable, Item, Table};
use tracing::warn;

use crate::mcp_file_injection::{self as receipts, McpFileSyncOutcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFormat {
    Json,
    Toml,
}

/// 一个 CLI 的项目级配置文件位置与格式。
#[derive(Debug, Clone, Copy)]
pub struct ProjectTarget {
    pub cli_id: &'static str,
    /// 相对项目根的路径段（`[".kimi-code", "mcp.json"]`）。
    pub rel: &'static [&'static str],
    pub format: FileFormat,
    /// server 表的顶层键（`mcpServers` / `mcp_servers`）。
    pub servers_key: &'static str,
    /// 在工具目录写 `.gitignore` 守卫（omp / jcode 的既有行为；新接入一律靠 `.git/info/exclude`）。
    pub tool_dir_guard: bool,
}

impl ProjectTarget {
    pub fn path(&self, project: &Path) -> PathBuf {
        self.rel
            .iter()
            .fold(project.to_path_buf(), |acc, part| acc.join(part))
    }

    fn rel_string(&self) -> String {
        self.rel.join("/")
    }
}

#[derive(Debug, Default)]
pub struct SyncOutcome {
    pub written: bool,
    pub injected: usize,
    pub removed: usize,
    /// 目标文件已被 git 跟踪：不写（否则会弄脏用户的仓库）。
    pub skipped_tracked: bool,
}

/// 把 desired 同步进项目文件；写入后把它（与 `.bak`）加进 `.git/info/exclude`。
pub fn sync(
    target: &ProjectTarget,
    project: &Path,
    desired: &BTreeMap<String, Value>,
) -> Result<SyncOutcome> {
    let path = target.path(project);
    if path.is_file() && is_git_tracked(project, &target.rel_string()) {
        warn!(
            cli_id = target.cli_id,
            file = %path.display(),
            "project MCP: target file is tracked by git, leaving it untouched"
        );
        return Ok(SyncOutcome {
            skipped_tracked: true,
            ..SyncOutcome::default()
        });
    }
    let outcome = match target.format {
        FileFormat::Json => receipts::sync_project_mcp_json(
            target.cli_id,
            project,
            target.rel,
            target.servers_key,
            desired,
            target.tool_dir_guard,
        )?,
        FileFormat::Toml => sync_toml(target, project, &path, desired)?,
    };
    if outcome.written {
        ensure_git_excluded(project, &target.rel_string());
    }
    Ok(SyncOutcome {
        written: outcome.written,
        injected: outcome.injected,
        removed: outcome.removed,
        skipped_tracked: false,
    })
}

fn sync_toml(
    target: &ProjectTarget,
    project: &Path,
    path: &Path,
    desired: &BTreeMap<String, Value>,
) -> Result<McpFileSyncOutcome> {
    let receipt = receipts::receipt_path(project, target.cli_id);
    let owned = receipts::read_receipt(&receipt);
    let original = match fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    if original.is_none() && desired.is_empty() && owned.is_empty() {
        return Ok(McpFileSyncOutcome::default());
    }
    let mut doc = match original.as_deref().unwrap_or("").parse::<DocumentMut>() {
        Ok(doc) => doc,
        Err(error) => {
            warn!(file = %path.display(), %error, "project MCP: TOML is invalid, leaving it untouched");
            return Ok(McpFileSyncOutcome::default());
        }
    };
    let Some(servers) = doc
        .entry(target.servers_key)
        .or_insert_with(|| {
            // 只用作 `[mcp_servers.<name>]` 的父表，不单独渲染一个空的 `[mcp_servers]`
            let mut table = Table::new();
            table.set_implicit(true);
            Item::Table(table)
        })
        .as_table_like_mut()
    else {
        warn!(file = %path.display(), "project MCP: server table is not a table, leaving it untouched");
        return Ok(McpFileSyncOutcome::default());
    };
    let mut outcome = McpFileSyncOutcome::default();
    for name in &owned {
        match desired.get(name) {
            Some(value) => {
                servers.insert(name, json_to_table(value));
                outcome.injected += 1;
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
        if servers.get(name).is_some() {
            warn!(server = %name, "project MCP: name collides with a user-owned entry, leaving it untouched");
            outcome.foreign_collisions.push(name.clone());
            continue;
        }
        servers.insert(name, json_to_table(value));
        outcome.injected += 1;
    }
    let next_owned: BTreeSet<String> = desired
        .keys()
        .filter(|name| !outcome.foreign_collisions.contains(name))
        .cloned()
        .collect();
    let updated = doc.to_string();
    let unchanged = original.as_deref().unwrap_or("") == updated;
    if unchanged && next_owned == owned {
        outcome.injected = 0;
        return Ok(outcome);
    }
    if !unchanged {
        if original.is_some() {
            let backup = path.with_extension("toml.bak");
            if let Err(error) = crate::config_backup::back_up_once(path, &backup, None) {
                warn!(file = %path.display(), %error, "project MCP: failed to back up config before rewrite (continuing)");
            }
        }
        crate::fs_atomic::write_atomic(path, updated)
            .with_context(|| format!("write {}", path.display()))?;
        outcome.written = true;
    }
    receipts::write_receipt(&receipt, &next_owned, project)?;
    Ok(outcome)
}

/// JSON 条目 → TOML 表：标量与字符串数组原样，嵌套对象（env / headers）为内联表。
fn json_to_table(value: &Value) -> Item {
    let mut table = Table::new();
    if let Some(object) = value.as_object() {
        for (key, field) in object {
            if let Some(item) = json_to_value(field) {
                table.insert(key, Item::Value(item));
            }
        }
    }
    Item::Table(table)
}

fn json_to_value(value: &Value) -> Option<toml_edit::Value> {
    match value {
        Value::String(text) => Some(text.as_str().into()),
        Value::Bool(flag) => Some((*flag).into()),
        Value::Number(number) => number.as_i64().map(Into::into),
        Value::Array(items) => {
            let mut array = toml_edit::Array::new();
            for item in items.iter().filter_map(json_to_value) {
                array.push(item);
            }
            Some(toml_edit::Value::Array(array))
        }
        Value::Object(map) => {
            let mut inline = InlineTable::new();
            for (key, field) in map {
                if let Some(item) = json_to_value(field) {
                    inline.insert(key, item);
                }
            }
            Some(toml_edit::Value::InlineTable(inline))
        }
        Value::Null => None,
    }
}

// ---------------------------------------------------------------------------
// git：已跟踪的不写，写了就排除
// ---------------------------------------------------------------------------

pub(crate) fn git(project: &Path, args: &[&str]) -> Option<std::process::Output> {
    if !project.is_dir() {
        return None;
    }
    let mut command = crate::no_window_command("git");
    command
        .args(args)
        .current_dir(project)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    command.output().ok()
}

fn is_git_tracked(project: &Path, rel: &str) -> bool {
    git(project, &["ls-files", "--error-unmatch", "--", rel])
        .is_some_and(|output| output.status.success())
}

/// 把 `<rel>` 与 `<rel>.bak` 加进仓库的 `info/exclude`（worktree 也落在共享的 common dir）。
/// 不是 git 仓库 / 没装 git 时什么都不做。
fn ensure_git_excluded(project: &Path, rel: &str) {
    let Some((prefix, exclude)) = git_exclude_location(project) else {
        return;
    };
    let patterns = [format!("/{prefix}{rel}"), format!("/{prefix}{rel}.bak")];
    add_exclude_patterns(
        &exclude,
        &patterns,
        "# CC-Panes: per-session MCP config (docs/110), never commit",
    );
}

/// 项目在仓库里的前缀（`--show-prefix`，根目录为空串）与 `info/exclude` 的绝对路径。
/// 不是 git 仓库 / 没装 git 时 None。
pub(crate) fn git_exclude_location(project: &Path) -> Option<(String, PathBuf)> {
    let output = git(
        project,
        &["rev-parse", "--show-prefix", "--git-path", "info/exclude"],
    )
    .filter(|output| output.status.success())?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let mut lines = text.lines();
    let (prefix, exclude) = (lines.next()?.to_string(), lines.next()?);
    let path = PathBuf::from(exclude.trim());
    let exclude = if path.is_absolute() {
        path
    } else {
        project.join(path)
    };
    Some((prefix, exclude))
}

/// 追加 exclude 里还没有的模式（前面加一行注释），返回本次真正追加的模式。
pub(crate) fn add_exclude_patterns(
    exclude: &Path,
    patterns: &[String],
    comment: &str,
) -> Vec<String> {
    let existing = fs::read_to_string(exclude).unwrap_or_default();
    let missing: Vec<String> = patterns
        .iter()
        .filter(|pattern| !existing.lines().any(|line| line.trim() == pattern.as_str()))
        .cloned()
        .collect();
    if missing.is_empty() {
        return Vec::new();
    }
    let mut next = existing;
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(comment);
    next.push('\n');
    for pattern in &missing {
        next.push_str(pattern);
        next.push('\n');
    }
    if let Some(parent) = exclude.parent() {
        let _ = fs::create_dir_all(parent);
    }
    match fs::write(exclude, next) {
        Ok(()) => missing,
        Err(error) => {
            warn!(file = %exclude.display(), %error, "failed to extend .git/info/exclude");
            Vec::new()
        }
    }
}

/// 删掉 exclude 里与 `patterns` 完全相同的行；`comment` 不为 None 时同一注释行也删掉。
/// 只删我们记过的行（调用方传收据里的列表），用户自己写的同名行不在收据里就不会被删。
pub(crate) fn remove_exclude_patterns(exclude: &Path, patterns: &[String], comment: Option<&str>) {
    if patterns.is_empty() && comment.is_none() {
        return;
    }
    let Ok(existing) = fs::read_to_string(exclude) else {
        return;
    };
    let kept: Vec<&str> = existing
        .lines()
        .filter(|line| {
            let line = line.trim();
            !patterns.iter().any(|pattern| pattern == line) && Some(line) != comment
        })
        .collect();
    let mut next = kept.join("\n");
    if !next.is_empty() {
        next.push('\n');
    }
    if next != existing {
        if let Err(error) = fs::write(exclude, next) {
            warn!(file = %exclude.display(), %error, "failed to clean .git/info/exclude");
        }
    }
}

// ---------------------------------------------------------------------------
// 跨进程锁：同一 (项目目录, CLI) 的「读租约 → 合并 → 写项目文件 / 收据 → 记租约」串行
// ---------------------------------------------------------------------------

/// 等锁的上限。临界区只有几次小文件读写与两三个 git 子进程，正常是毫秒级；批量派发十几个
/// 会话排队也远小于它。持有者卡死（如 git 挂住）时不能让启动跟着无限挂起。
pub(crate) const PROJECT_LOCK_TIMEOUT: Duration = Duration::from_secs(10);

fn locks_dir(data_dir: &Path) -> PathBuf {
    // 与租约目录并列（不放进租约目录：那里每个文件都会被当成租约读）；不写进用户仓库。
    data_dir.join("cli-adapters").join("project-mcp-locks")
}

/// 锁文件路径：`<cli>-<规范化项目路径的 FNV-1a 64>.lock`。哈希必须跨进程 / 跨编译稳定
/// （桌面端与 daemon 是两个二进制），所以不用 `DefaultHasher`。
fn project_lock_path(data_dir: &Path, cli_id: &str, project: &Path) -> PathBuf {
    let canonical = fs::canonicalize(project).unwrap_or_else(|_| project.to_path_buf());
    let key = canonical.to_string_lossy();
    let key = key.trim_end_matches(['/', '\\']);
    let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |acc, byte| {
        (acc ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    let cli: String = cli_id
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect();
    locks_dir(data_dir).join(format!("{cli}-{hash:016x}.lock"))
}

/// 共享项目 MCP 文件的独占锁守卫（OS 级 advisory 锁：Unix `flock`，Windows `LockFileEx`，
/// 经 std `File::try_lock`）。drop 即释放——含 panic 展开与 `?` 提前返回；持有进程崩溃时
/// 由 OS 收回，不会留下僵死的锁。锁文件本身不删（删掉再建会让两个进程各锁一个 inode）。
#[derive(Debug)]
pub struct ProjectMcpLock {
    file: Option<fs::File>,
}

impl ProjectMcpLock {
    /// 是否真的持有锁（false = 等锁超时或锁文件打不开，按无锁继续）。
    pub fn is_held(&self) -> bool {
        self.file.is_some()
    }
}

impl Drop for ProjectMcpLock {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            let _ = file.unlock();
        }
    }
}

/// 拿 (项目目录, CLI) 的锁，最多等 [`PROJECT_LOCK_TIMEOUT`]。
///
/// 超时 / 锁文件不可用时 warn 后返回一个**未持锁**的守卫，调用方照常继续：退回加锁前的
/// 行为（最坏是并发会话互相覆盖条目），而不是让这次启动丢掉全部 MCP 或无限挂住；会话结束
/// 的回收同理，宁可冒竞态也不把我们的条目永久留在用户项目里。
pub fn lock_project(data_dir: &Path, cli_id: &str, project: &Path) -> ProjectMcpLock {
    lock_project_within(data_dir, cli_id, project, PROJECT_LOCK_TIMEOUT)
}

pub(crate) fn lock_project_within(
    data_dir: &Path,
    cli_id: &str,
    project: &Path,
    timeout: Duration,
) -> ProjectMcpLock {
    let path = project_lock_path(data_dir, cli_id, project);
    match acquire_lock(&path, timeout) {
        Ok(Some(file)) => ProjectMcpLock { file: Some(file) },
        Ok(None) => {
            warn!(
                cli_id,
                project = %project.display(),
                lock = %path.display(),
                timeout_ms = timeout.as_millis() as u64,
                "project MCP: timed out waiting for the project lock, continuing unlocked"
            );
            ProjectMcpLock { file: None }
        }
        Err(error) => {
            warn!(
                cli_id,
                lock = %path.display(),
                %error,
                "project MCP: project lock unavailable, continuing unlocked"
            );
            ProjectMcpLock { file: None }
        }
    }
}

/// 非阻塞试锁 + 退避轮询（std 的阻塞 `lock()` 没有超时）。Ok(None) = 超时。
fn acquire_lock(path: &Path, timeout: Duration) -> std::io::Result<Option<fs::File>> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    let deadline = std::time::Instant::now() + timeout;
    let mut backoff = Duration::from_millis(2);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(fs::TryLockError::WouldBlock) => {}
            Err(fs::TryLockError::Error(error)) => return Err(error),
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return Ok(None);
        }
        std::thread::sleep(backoff.min(deadline - now));
        backoff = (backoff * 2).min(Duration::from_millis(50));
    }
}

// ---------------------------------------------------------------------------
// 会话租约：最后一个会话结束时才清理同项目的共享文件
// ---------------------------------------------------------------------------

/// 崩溃遗留的租约最多挡这么久的清理（与退休配置的保留期一致）。
pub(crate) const LEASE_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

fn leases_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("cli-adapters").join("project-mcp-leases")
}

fn lease_path(data_dir: &Path, session_id: &str) -> Option<PathBuf> {
    let safe = !session_id.is_empty()
        && session_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
    safe.then(|| leases_dir(data_dir).join(format!("{session_id}.json")))
}

/// 记一份本会话的租约，连同本会话想要的条目（并发会话在同一目录写同一份文件时，
/// 按所有有效租约的并集写，后启动的会话不会把先启动的会话的条目冲掉）。
pub fn write_lease(
    data_dir: &Path,
    session_id: &str,
    cli_id: &str,
    project: &Path,
    servers: &BTreeMap<String, Value>,
) {
    let Some(path) = lease_path(data_dir, session_id) else {
        return;
    };
    let body = json!({
        "cliId": cli_id,
        "projectPath": project.to_string_lossy(),
        "servers": servers,
    });
    let written = fs::create_dir_all(leases_dir(data_dir))
        .map_err(anyhow::Error::from)
        .and_then(|_| crate::atomic_file::write_atomic(&path, body.to_string()));
    if let Err(error) = written {
        warn!(%error, "project MCP: failed to record session lease");
    }
}

fn read_lease_value(path: &Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

fn read_lease(path: &Path) -> Option<(String, PathBuf)> {
    let value = read_lease_value(path)?;
    Some((
        value.get("cliId")?.as_str()?.to_string(),
        PathBuf::from(value.get("projectPath")?.as_str()?),
    ))
}

/// 读本会话的租约（不删除）：回收前先据此拿 (项目, CLI) 锁，再在锁内 [`take_lease`]。
pub fn peek_lease(data_dir: &Path, session_id: &str) -> Option<(String, PathBuf)> {
    read_lease(&lease_path(data_dir, session_id)?)
}

/// 取走本会话的租约（读出后删除）。
pub fn take_lease(data_dir: &Path, session_id: &str) -> Option<(String, PathBuf)> {
    let path = lease_path(data_dir, session_id)?;
    let lease = read_lease(&path)?;
    let _ = fs::remove_file(&path);
    Some(lease)
}

/// 同一 (CLI, 目录) 上其余有效租约想要的条目并集（`exclude_session` 是调用方自己）。
/// 名字冲突时先读到的胜出——同一 CLI 渲染出的同名条目内容一致（占位符 / 代理），无所谓先后。
pub fn other_lease_servers(
    data_dir: &Path,
    cli_id: &str,
    project: &Path,
    exclude_session: &str,
) -> (bool, BTreeMap<String, Value>) {
    let mut union = BTreeMap::new();
    let mut any = false;
    let Ok(entries) = fs::read_dir(leases_dir(data_dir)) else {
        return (any, union);
    };
    let now = SystemTime::now();
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    let own = lease_path(data_dir, exclude_session);
    for path in paths {
        if own.as_deref() == Some(path.as_path()) {
            continue;
        }
        let fresh = fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age < LEASE_TTL);
        if !fresh {
            continue;
        }
        let Some(value) = read_lease_value(&path) else {
            continue;
        };
        let same = value.get("cliId").and_then(Value::as_str) == Some(cli_id)
            && value
                .get("projectPath")
                .and_then(Value::as_str)
                .is_some_and(|other| Path::new(other) == project);
        if !same {
            continue;
        }
        any = true;
        if let Some(servers) = value.get("servers").and_then(Value::as_object) {
            for (name, entry) in servers {
                union.entry(name.clone()).or_insert_with(|| entry.clone());
            }
        }
    }
    (any, union)
}

pub fn has_other_lease(data_dir: &Path, cli_id: &str, project: &Path) -> bool {
    let Ok(entries) = fs::read_dir(leases_dir(data_dir)) else {
        return false;
    };
    let now = SystemTime::now();
    entries.flatten().any(|entry| {
        let fresh = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age < LEASE_TTL);
        fresh
            && read_lease(&entry.path()).is_some_and(|(other_cli, other_project)| {
                other_cli == cli_id && other_project == project
            })
    })
}

#[cfg(test)]
mod lock_tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(50);

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let (data, project) = (root.path().join("d"), root.path().join("p"));
        fs::create_dir_all(&project).unwrap();
        (root, data, project)
    }

    #[test]
    fn lock_is_exclusive_and_released_on_drop() {
        let (_root, data, project) = fixture();
        let held = lock_project(&data, "kimi", &project);
        assert!(held.is_held());
        // 另一个句柄（等同另一个进程）拿不到，超时后返回未持锁的守卫而不是挂住
        let started = std::time::Instant::now();
        let contender = lock_project_within(&data, "kimi", &project, SHORT);
        assert!(!contender.is_held());
        assert!(started.elapsed() < Duration::from_secs(5));
        drop(contender);
        drop(held);
        assert!(lock_project_within(&data, "kimi", &project, SHORT).is_held());
    }

    #[test]
    fn lock_is_keyed_by_cli_and_canonical_project() {
        let (_root, data, project) = fixture();
        let _held = lock_project(&data, "kimi", &project);
        // 其他 CLI / 其他目录互不阻塞
        assert!(lock_project_within(&data, "grok", &project, SHORT).is_held());
        let other = project.parent().unwrap().join("q");
        fs::create_dir_all(&other).unwrap();
        assert!(lock_project_within(&data, "kimi", &other, SHORT).is_held());
        // 同一目录换个写法（尾部分隔符、`..`）是同一把锁
        let spelled = project.join("..").join("p").join("");
        assert!(!lock_project_within(&data, "kimi", &spelled, SHORT).is_held());
        // 锁文件落在数据目录，不在项目里
        assert!(locks_dir(&data).is_dir());
        assert_eq!(fs::read_dir(&project).unwrap().count(), 0);
    }

    #[test]
    fn lock_is_released_on_error_return_and_panic() {
        let (_root, data, project) = fixture();
        let failing = || -> Result<()> {
            let _lock = lock_project(&data, "kimi", &project);
            anyhow::bail!("sync failed")
        };
        assert!(failing().is_err());
        assert!(lock_project_within(&data, "kimi", &project, SHORT).is_held());

        let panicked = std::panic::catch_unwind(|| {
            let _lock = lock_project(&data, "kimi", &project);
            panic!("boom");
        });
        assert!(panicked.is_err());
        assert!(lock_project_within(&data, "kimi", &project, SHORT).is_held());
    }

    #[test]
    fn waiter_gets_the_lock_once_the_holder_releases() {
        let (_root, data, project) = fixture();
        let held = lock_project(&data, "kimi", &project);
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| lock_project(&data, "kimi", &project).is_held());
            std::thread::sleep(Duration::from_millis(100));
            drop(held);
            assert!(waiter.join().unwrap());
        });
    }
}
