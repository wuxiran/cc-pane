//! 同一会话散在几个目录里的副本：合成一条记录落库。

use super::file_meta::modified_mtime_ms;
use super::scan_roots::ScanRoot;
use super::UsageStatsService;
use crate::services::cli_sessions::{SessionCopies, UsageScanner};
use anyhow::{anyhow, Context, Result};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// 同一会话的其他副本的扫描状态键前缀。
const COPY_STATE_PREFIX: &str = "copy:";
/// 一组副本上次合并时的批次号的键前缀，见 [`UsageStatsService::scan_copies`]。
const COPY_BATCH_PREFIX: &str = "copies:";

/// 一份副本：路径、扫描状态键、大小、修改时间。
type CopySource = (PathBuf, String, u64, i64);

/// 查看副本的结果。
struct CopyChanges {
    sources: Vec<CopySource>,
    /// 以前单独记过账的副本，要撤掉。
    recorded_alone: Vec<String>,
    changed: bool,
}

impl UsageStatsService {
    /// 几个根里相对路径相同的文件合成一条记录，记在第一个根（默认目录）的路径下，不管那里有没有
    /// 这个文件。这样会话复制、搬走、再搬回来，都还是同一条。返回值同 [`Self::scan_root`]。
    pub(super) fn scan_copied_roots(&self, copies: &dyn SessionCopies, roots: &[ScanRoot]) -> bool {
        let Some(first) = roots.first() else {
            return true;
        };
        let mut by_relative: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
        for root in roots {
            for path in self.list_root_files(root) {
                let relative = path.strip_prefix(&root.path).unwrap_or(&path).to_path_buf();
                by_relative.entry(relative).or_default().push(path);
            }
        }
        by_relative.into_iter().all(|(relative, files)| {
            let recorded_as = first.path.join(relative);
            let result = self.scan_copies(first.scanner, copies, &files, &recorded_as);
            self.may_continue(first, &recorded_as, result)
        })
    }

    /// `files` 是同一会话的全部副本，合成一份以 `recorded_as` 的名义落库。
    ///
    /// 默认目录那份沿用以前的扫描状态，没有别的副本时与普通文件完全一样（升级后不重读）；
    /// 其余副本的状态另存一个键，原键只说明「它以前单独记过账」，要撤掉。
    ///
    /// 副本的状态里带着合并批次：某份副本缺席时（目录从设置里移除、盘没挂上）若重算过，
    /// 它回来后即使没变也要重新并进来。只是缺席、其余没变则不重算，已记下的用量保留。
    fn scan_copies(
        &self,
        scanner: &dyn UsageScanner,
        copies: &dyn SessionCopies,
        files: &[PathBuf],
        recorded_as: &Path,
    ) -> Result<()> {
        let batch_key = format!("{COPY_BATCH_PREFIX}{}", recorded_as.to_string_lossy());
        let batch = self.scan_state(&batch_key)?.map(|(batch, _)| batch);
        let CopyChanges {
            sources,
            recorded_alone,
            changed,
        } = self.inspect_copies(files, recorded_as, batch)?;
        if sources.is_empty() || (!changed && recorded_alone.is_empty()) {
            return Ok(());
        }

        let paths: Vec<PathBuf> = sources.iter().map(|(path, ..)| path.clone()).collect();
        let scan = copies
            .scan(&paths)
            .map_err(|e| anyhow!(e))
            .with_context(|| format!("Failed to parse usage jsonl: {}", recorded_as.display()))?;
        let aggregated = self.aggregate(scanner, &paths[0], &scan);
        let _permit = self
            .background_write_gate
            .try_write()
            .ok_or_else(|| anyhow!(crate::services::BACKGROUND_WRITES_PAUSED))?;
        self.store_usage(&recorded_as.to_string_lossy(), aggregated)?;
        for key in &recorded_alone {
            self.repo
                .delete_jsonl_stats(key)
                .and_then(|()| self.repo.upsert_scan_state(key, 0, 0))
                .map_err(|e| anyhow!(e))?;
        }
        self.save_copy_states(&sources, recorded_as, &batch_key, batch)
    }

    /// 逐个查看副本的当前状态，与上次扫描时记下的比较。
    fn inspect_copies(
        &self,
        files: &[PathBuf],
        recorded_as: &Path,
        batch: Option<u64>,
    ) -> Result<CopyChanges> {
        let mut sources: Vec<CopySource> = Vec::new();
        let mut recorded_alone: Vec<String> = Vec::new();
        let mut real_paths = HashSet::new();
        let mut changed = false;
        for path in files {
            let key = path.to_string_lossy().into_owned();
            let state_key = if path == recorded_as {
                key
            } else {
                if self.scan_state(&key)?.is_some_and(|state| state != (0, 0)) {
                    recorded_alone.push(key.clone());
                }
                // 读不了的副本不能拖累其他副本。
                if files.len() > 1 && fs::File::open(path).is_err() {
                    continue;
                }
                format!("{COPY_STATE_PREFIX}{key}")
            };
            // 软链指向的是同一个文件。
            if files.len() > 1
                && !real_paths.insert(path.canonicalize().unwrap_or_else(|_| path.clone()))
            {
                continue;
            }
            let metadata = fs::metadata(path).with_context(|| {
                format!("Failed to read usage jsonl metadata: {}", path.display())
            })?;
            let identity = (metadata.len(), modified_mtime_ms(&metadata));
            let known = match batch {
                Some(batch) if path != recorded_as => Some(in_batch(identity, batch)),
                None if path != recorded_as => None,
                _ => Some(identity),
            };
            changed |= known.is_none() || self.scan_state(&state_key)? != known;
            sources.push((path.clone(), state_key, identity.0, identity.1));
        }
        Ok(CopyChanges {
            sources,
            recorded_alone,
            changed,
        })
    }

    /// 写回各份副本与合并批次的扫描状态。调用方持有写库许可。
    fn save_copy_states(
        &self,
        sources: &[CopySource],
        recorded_as: &Path,
        batch_key: &str,
        batch: Option<u64>,
    ) -> Result<()> {
        // 状态最后写：中途失败的话下一轮会重来。
        let save = |key: &str, (len, mtime_ms): (u64, i64)| {
            self.repo
                .upsert_scan_state(key, len, mtime_ms)
                .map_err(|e| anyhow!(e))
                .context("Failed to update usage scan state")
        };
        let default_key = recorded_as.to_string_lossy();
        let only_default = sources.iter().all(|(path, ..)| path == recorded_as);
        let new_batch = stable_hash(&sources);
        if !only_default || batch.is_some() {
            save(batch_key, (new_batch, 0))?;
        }
        if sources.iter().all(|(path, ..)| path != recorded_as)
            && self.scan_state(&default_key)?.is_some()
        {
            save(&default_key, (0, 0))?;
        }
        for (path, state_key, len, mtime_ms) in sources {
            let identity = (*len, *mtime_ms);
            let state = if path == recorded_as {
                identity
            } else {
                in_batch(identity, new_batch)
            };
            save(state_key, state)?;
        }
        Ok(())
    }
}

/// 存进扫描状态的哈希；去掉最高位，数据库里是有符号整数。
fn stable_hash(value: &impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish() >> 1
}

/// 副本的扫描状态：大小里掺进合并批次，换了批次就对不上。
fn in_batch((len, mtime_ms): (u64, i64), batch: u64) -> (u64, i64) {
    (stable_hash(&(len, batch)), mtime_ms)
}
