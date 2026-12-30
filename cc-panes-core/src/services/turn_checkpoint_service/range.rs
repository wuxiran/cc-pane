//! 从某一轮起到最新一轮的整段恢复（「从这里编辑」用）。
//!
//! 等于把这些回合连起来当成一轮：恢复到第一轮开始前的内容。单轮恢复的安全检查全部沿用，
//! 另外多一条：两轮之间被别人改过的文件不归任何回合管，碰到就拒绝，不碰到就原样留下。
use super::*;
use std::collections::BTreeSet;

struct Range {
    /// 首轮的 before + 末轮的 after，其余字段取自首轮。
    merged: TurnCheckpointRecord,
    records: Vec<TurnCheckpointRecord>,
    touched: BTreeSet<String>,
}

impl TurnCheckpointService {
    /// Review every turn of `chat_id` from checkpoint `id` through the latest as one interval.
    pub fn review_since(&self, chat_id: &str, id: &str) -> AppResult<TurnCheckpointReview> {
        let active = self.lock()?;
        let range = self.load_range(chat_id, id)?;
        self.build_scoped_review(range.merged, &active, Some(&range.touched))
            .map(|(review, _)| review)
    }

    pub fn restore_since(
        &self,
        chat_id: &str,
        id: &str,
        revision: &str,
    ) -> AppResult<RestoreTurnCheckpointResult> {
        let active = self.lock()?;
        let range = self.load_range(chat_id, id)?;
        let (review, current) =
            self.build_scoped_review(range.merged, &active, Some(&range.touched))?;
        let (restored_paths, recovery_id) = self.publish(&review, current, revision)?;
        let restored_at = now();
        let mut warning = None;
        for mut record in range.records {
            record.restored_at = Some(restored_at.clone());
            if let Err(error) = self.save(&record) {
                warning = Some(error.to_string());
            }
        }
        Ok(RestoreTurnCheckpointResult {
            restored_paths,
            recovery_id,
            warning,
        })
    }

    fn load_range(&self, chat_id: &str, id: &str) -> AppResult<Range> {
        let mut records = self.read_records(chat_id)?;
        let position = records
            .iter()
            .position(|record| record.id == id)
            .ok_or_else(|| AppError::from("This checkpoint does not belong to the chat"))?;
        records.truncate(position + 1);
        records.reverse();
        let mut merged = records[0].clone();
        // 已经整轮恢复过的后续回合没有净改动；之后若又被改，下面的间隙检查会发现。
        if merged.restored_at.is_none() {
            records.retain(|record| record.restored_at.is_none());
        }
        merged.after = records.last().and_then(|record| record.after.clone());
        merged.completed_at = records
            .last()
            .and_then(|record| record.completed_at.clone());
        let mut touched = BTreeSet::new();
        merged.unavailable_reason = match self.inspect(&records, &mut touched)? {
            Some(reason) => Some(reason),
            None => merged.unavailable_reason,
        };
        Ok(Range {
            merged,
            records,
            touched,
        })
    }

    /// 收集各回合改过的路径；返回这段不能恢复的原因。
    fn inspect(
        &self,
        records: &[TurnCheckpointRecord],
        touched: &mut BTreeSet<String>,
    ) -> AppResult<Option<String>> {
        let mut between = BTreeSet::new();
        let mut previous: Option<&TurnCheckpointRecord> = None;
        for record in records {
            if let Some(reason) = &record.unavailable_reason {
                return Ok(Some(reason.clone()));
            }
            let (Some(before), Some(after)) = (&record.before, &record.after) else {
                return Ok(Some(
                    "A turn in this range has no complete checkpoint; restore is unavailable"
                        .into(),
                ));
            };
            touched.extend(self.changed_paths(before, after)?);
            if let Some(last) = previous {
                let left = last.after.as_ref().unwrap_or(before);
                if last.cwd != record.cwd || left.head != before.head {
                    return Ok(Some(
                        "The working directory or Git HEAD changed between these turns; restore is unavailable".into(),
                    ));
                }
                between.extend(self.changed_paths(left, before)?);
            }
            previous = Some(record);
        }
        let overlaps = between.iter().any(|path| {
            touched.iter().any(|other| {
                path == other
                    || path
                        .strip_prefix(other.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
                    || other
                        .strip_prefix(path.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            })
        });
        Ok(overlaps.then(|| {
            "A changed file was also edited between turns; restore is blocked to preserve those edits".into()
        }))
    }

    fn changed_paths(
        &self,
        left: &crate::models::RepositorySnapshot,
        right: &crate::models::RepositorySnapshot,
    ) -> AppResult<Vec<String>> {
        if left.tree == right.tree {
            return Ok(Vec::new());
        }
        let left = self.entries(left)?;
        let right = self.entries(right)?;
        Ok(left
            .keys()
            .chain(right.keys())
            .filter(|path| left.get(*path) != right.get(*path))
            .cloned()
            .collect())
    }
}
