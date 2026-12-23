//! 两张会话表（宿主表 `SessionHost.sessions` + 业务 `session_meta`）的成对访问。
//!
//! 锁顺序见 `TerminalService` 的类型文档：host → meta，绝不反向。这里是唯一
//! 同时拿两把锁的入口，所有成对增删都经由它，保证两张表 key 集合在锁外恒相同。
//!
//! 宿主不知道 meta 的存在：它只交出自己会话表的 guard（`SessionHost::lock_sessions`），
//! 「持有 host guard 时再锁 meta」由这里负责。

use super::*;
use std::sync::MutexGuard;

/// 按 host → meta 顺序同时持有两张会话表。
///
/// 字段按声明顺序析构：先放 host 再放 meta。放锁顺序与死锁无关，只是固定下来便于推理。
pub(super) struct SessionTablesGuard<'a> {
    host: HostSessionsGuard<'a>,
    meta: MutexGuard<'a, HashMap<String, SessionMeta>>,
}

/// 任一会话表锁中毒。
pub(super) struct SessionTablesPoisoned;

/// 一个会话的两半（成对移除时返回）。
pub(super) struct SessionPair {
    pub(super) host: HostSession,
    pub(super) meta: SessionMeta,
}

impl<'a> SessionTablesGuard<'a> {
    /// 成对登记（同 id 覆盖旧会话的两半）。
    pub(super) fn insert(&mut self, session_id: &str, host: HostSession, meta: SessionMeta) {
        self.host.insert(session_id.to_string(), host);
        self.meta.insert(session_id.to_string(), meta);
    }

    /// 成对移除。两边总是成对存在；万一只剩一半，也一并清掉，并按「会话不存在」返回。
    pub(super) fn remove(&mut self, session_id: &str) -> Option<SessionPair> {
        let host = self.host.remove(session_id);
        let meta = self.meta.remove(session_id);
        // 只记日志不 panic：这里两把表锁都持有，debug_assert 一旦触发会同时毒化两张表，
        // 之后所有走 guard 的调用全部失败——比不一致本身的后果更大。
        if host.is_some() != meta.is_some() {
            warn!(
                session_id = %session_id,
                has_host = host.is_some(),
                has_meta = meta.is_some(),
                "session tables out of sync; dropping the orphaned half"
            );
        }
        Some(SessionPair {
            host: host?,
            meta: meta?,
        })
    }

    /// 两半都在才算会话存在。
    pub(super) fn get(&self, session_id: &str) -> Option<(&HostSession, &SessionMeta)> {
        Some((self.host.get(session_id)?, self.meta.get(session_id)?))
    }

    /// 遍历全部会话（以 host 表为准，跳过缺 meta 的条目——按不变量不会出现）。
    pub(super) fn iter(&self) -> impl Iterator<Item = (&String, &HostSession, &SessionMeta)> {
        self.host
            .iter()
            .filter_map(|(id, host)| self.meta.get(id).map(|meta| (id, host, meta)))
    }

    /// 成对清空，返回所有会话（以 host 表为准）。
    pub(super) fn drain(&mut self) -> Vec<(String, SessionPair)> {
        let mut meta = std::mem::take(&mut *self.meta);
        self.host
            .drain()
            .filter_map(|(id, host)| {
                let meta = meta.remove(&id)?;
                Some((id, SessionPair { host, meta }))
            })
            .collect()
    }

    pub(super) fn len(&self) -> usize {
        self.host.len()
    }
}

/// 按 host → meta 顺序拿两张表；任一中毒即失败。
pub(super) fn lock_session_tables<'a>(
    host: &'a SessionHost,
    meta: &'a Mutex<HashMap<String, SessionMeta>>,
) -> Result<SessionTablesGuard<'a>, SessionTablesPoisoned> {
    let host = host.lock_sessions().map_err(|_| SessionTablesPoisoned)?;
    let meta = meta.lock().map_err(|_| SessionTablesPoisoned)?;
    Ok(SessionTablesGuard { host, meta })
}

/// 同上，但中毒时照常取出内部数据（对应原先 `unwrap_or_else(into_inner)` 的调用点）。
pub(super) fn lock_session_tables_recover<'a>(
    host: &'a SessionHost,
    meta: &'a Mutex<HashMap<String, SessionMeta>>,
) -> SessionTablesGuard<'a> {
    let host = host.lock_sessions_recover();
    let meta = meta.lock().unwrap_or_else(|error| error.into_inner());
    SessionTablesGuard { host, meta }
}

impl TerminalService {
    /// 按 host → meta 顺序拿两张会话表。
    pub(super) fn lock_session_tables(
        &self,
    ) -> Result<SessionTablesGuard<'_>, SessionTablesPoisoned> {
        lock_session_tables(&self.host, &self.session_meta)
    }

    /// 同上，中毒时恢复内部数据。
    pub(super) fn lock_session_tables_recover(&self) -> SessionTablesGuard<'_> {
        lock_session_tables_recover(&self.host, &self.session_meta)
    }
}

#[cfg(test)]
#[path = "session_tables_tests.rs"]
mod tests;
