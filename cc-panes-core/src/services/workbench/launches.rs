//! 手建卡与新会话的精确绑定：从卡上开终端时登记 launch id，新会话的启动记录
//! 带着同一个 launch id，第一次被工作台看到（第一句 hook 或对账）就归到这张卡。
//! 思路借鉴 wb/try-codex 的 `onLaunchId` + launch 追踪；这里把映射放在后端，
//! hook 先到还是前端先看到会话都能对上。10 分钟同项目同 CLI 认领仍是兜底。
use super::*;
use chrono::Duration;

/// 登记多久内有效（与认领窗口同口径）。
pub const EXPECTED_LAUNCH_TTL_MINUTES: i64 = CLAIM_WINDOW_MINUTES;

impl WorkbenchService {
    /// 前端从这张卡开了一个终端。任务不存在时报错；launch id 为空忽略。
    pub fn expect_launch(&self, task_id: &str, launch_id: &str) -> AppResult<()> {
        self.expect_launch_at(task_id, launch_id, Utc::now())
    }

    pub fn expect_launch_at(
        &self,
        task_id: &str,
        launch_id: &str,
        now: DateTime<Utc>,
    ) -> AppResult<()> {
        let launch_id = launch_id.trim();
        if launch_id.is_empty() {
            return Ok(());
        }
        self.require_task(task_id)?;
        let mut map = self.expected_launches();
        prune(&mut map, now);
        map.insert(launch_id.to_string(), (task_id.to_string(), now));
        Ok(())
    }

    /// 这个会话是不是从某张卡上开的（不消费）。
    pub(super) fn expects_launch(&self, context: &SessionContext, now: DateTime<Utc>) -> bool {
        let Some(launch_id) = context.launch_id.as_deref() else {
            return false;
        };
        let mut map = self.expected_launches();
        prune(&mut map, now);
        map.contains_key(launch_id)
    }

    /// 取出并消费登记：一个 launch 只归位一次。卡已经删了就当没登记。
    pub(super) fn take_expected_launch(
        &self,
        context: &SessionContext,
        now: DateTime<Utc>,
    ) -> AppResult<Option<String>> {
        let Some(launch_id) = context.launch_id.as_deref() else {
            return Ok(None);
        };
        let entry = {
            let mut map = self.expected_launches();
            prune(&mut map, now);
            map.remove(launch_id)
        };
        match entry {
            Some((task_id, _)) if self.repo.get_task(&task_id)?.is_some() => Ok(Some(task_id)),
            _ => Ok(None),
        }
    }

    fn expected_launches(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<String, (String, DateTime<Utc>)>> {
        self.expected_launches
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn prune(map: &mut HashMap<String, (String, DateTime<Utc>)>, now: DateTime<Utc>) {
    let cutoff = now - Duration::minutes(EXPECTED_LAUNCH_TTL_MINUTES);
    map.retain(|_, (_, at)| *at >= cutoff);
}
