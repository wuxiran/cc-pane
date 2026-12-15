//! docs/123 S2b：写入门控的状态切换（Codex S2 第二轮 #4、#10）。

use std::time::Duration;

use cc_panes_core::repository::{HostPlatform, LATEST_SCHEMA_VERSION};

use super::*;
use crate::db_open::fixtures::{set_version, DesktopDb};
use crate::db_open::{open_web_database, EffectiveDbMode, WebDatabase};

fn open(fx: &DesktopDb) -> WebDatabase {
    open_web_database(&fx.path, EffectiveDbMode::Follower, HostPlatform::default())
        .expect("open companion")
}

fn access_of(opened: &WebDatabase) -> FollowerAccess {
    opened.access.status().expect("restricted").access
}

#[tokio::test]
async fn desktop_migration_makes_web_writable_without_restart() {
    let fx = DesktopDb::older("upgrade");
    let opened = open(&fx);
    assert_eq!(
        access_of(&opened),
        FollowerAccess::ReadOnly(ReadOnlyReason::SchemaOlder)
    );
    let gate = opened.access.background_gate();
    assert!(
        gate().is_none(),
        "background writers paused while read-only"
    );

    set_version(&fx.path, LATEST_SCHEMA_VERSION);
    let status = opened.access.refresh().await.expect("restricted");
    assert_eq!(status.access, FollowerAccess::ReadWrite);
    assert_eq!(status.schema_version, LATEST_SCHEMA_VERSION);
    assert!(opened.database.follower_status().unwrap().access == FollowerAccess::ReadWrite);
    assert!(gate().is_some(), "background writers resume");
}

#[tokio::test]
async fn write_request_rechecks_a_stale_read_only_cache() {
    let fx = DesktopDb::older("recheck");
    let opened = open(&fx);
    let status = opened.access.begin_write().await.expect_err("read-only");
    assert_eq!(
        status.access,
        FollowerAccess::ReadOnly(ReadOnlyReason::SchemaOlder)
    );
    // 桌面迁移完；没有后台重查，下一个写请求自己重查。
    set_version(&fx.path, LATEST_SCHEMA_VERSION);
    let permit = opened.access.begin_write().await.expect("writable now");
    assert!(permit.is_some());
}

/// Codex S2 第二轮 #4：已放行的写请求跑到一半时，库变成不可写（这里是更新的桌面迁过），
/// 权限切换必须等它结束，连接在它整个 handler 期间保持可写。
#[tokio::test]
async fn read_only_transition_waits_for_in_flight_writes() {
    let fx = DesktopDb::new("transition");
    let opened = open(&fx);
    assert_eq!(access_of(&opened), FollowerAccess::ReadWrite);
    let permit = opened.access.begin_write().await.expect("writable");

    set_version(&fx.path, LATEST_SCHEMA_VERSION + 1);
    let access = opened.access.clone();
    let refresh = tokio::spawn(async move { access.refresh().await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!refresh.is_finished(), "transition waits for the permit");
    assert!(
        opened.database.follower_status().unwrap().access == FollowerAccess::ReadWrite,
        "connection stays writable for the in-flight request"
    );
    // 「待只读」已发布：新请求、后台任务立刻看到只读，不排在切换后面。
    assert_eq!(
        access_of(&opened),
        FollowerAccess::ReadOnly(ReadOnlyReason::SchemaNewer)
    );
    assert!(opened.access.background_gate()().is_none());
    let rejected = tokio::time::timeout(Duration::from_secs(1), opened.access.begin_write())
        .await
        .expect("begin_write does not queue behind the transition");
    assert!(rejected.is_err());

    drop(permit);
    let status = tokio::time::timeout(Duration::from_secs(5), refresh)
        .await
        .expect("transition completes")
        .expect("join")
        .expect("restricted");
    assert_eq!(
        status.access,
        FollowerAccess::ReadOnly(ReadOnlyReason::SchemaNewer)
    );
    assert!(opened.database.follower_status().unwrap().access != FollowerAccess::ReadWrite);
    assert!(opened.access.begin_write().await.is_err());
}

/// 切换在等写锁时被取消（重查任务被丢弃）：「待只读」留在缓存里，但连接还可写。
/// 下一次重查必须按连接的实际状态补上 `follower access`，不能因为缓存已是只读就跳过。
#[tokio::test]
async fn abandoned_transition_is_completed_by_the_next_refresh() {
    let fx = DesktopDb::new("abandoned");
    let opened = open(&fx);
    let permit = opened.access.begin_write().await.expect("writable");
    set_version(&fx.path, LATEST_SCHEMA_VERSION + 1);
    let access = opened.access.clone();
    let refresh = tokio::spawn(async move { access.refresh().await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    refresh.abort();
    let _ = refresh.await;
    assert_eq!(
        access_of(&opened),
        FollowerAccess::ReadOnly(ReadOnlyReason::SchemaNewer)
    );
    assert!(opened.database.follower_status().unwrap().access == FollowerAccess::ReadWrite);
    // 写请求的当场重查不等在途写请求：拿不到写锁就按「待只读」立刻拒绝。
    let rejected = tokio::time::timeout(Duration::from_secs(1), opened.access.begin_write())
        .await
        .expect("begin_write re-check does not wait for in-flight writes");
    assert!(rejected.is_err());

    drop(permit);
    let status = tokio::time::timeout(Duration::from_secs(5), opened.access.refresh())
        .await
        .expect("refresh")
        .expect("restricted");
    assert_eq!(
        status.access,
        FollowerAccess::ReadOnly(ReadOnlyReason::SchemaNewer)
    );
    assert!(
        opened.database.follower_status().unwrap().access != FollowerAccess::ReadWrite,
        "follower access applied"
    );
}

/// Codex S2b 第二轮 MEDIUM：请求看到缓存可写之后、取读锁之前，切换已经排上写锁
/// （这里直接排一个写者，缓存还没来得及改）。tokio 的 `RwLock` 写者优先，
/// `read_owned().await` 会排在所有在途许可后面；必须不等待、按只读拒绝。
#[tokio::test]
async fn write_admission_fails_closed_when_a_transition_is_queued() {
    let fx = DesktopDb::new("queued-writer");
    let opened = open(&fx);
    let in_flight = opened.access.begin_write().await.expect("writable");
    let transition = opened
        .access
        .inner
        .as_ref()
        .expect("restricted")
        .transition
        .clone();
    let writer = tokio::spawn(async move { drop(transition.write_owned().await) });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !writer.is_finished(),
        "writer queued behind the in-flight permit"
    );
    assert_eq!(
        access_of(&opened),
        FollowerAccess::ReadWrite,
        "cache still writable"
    );

    let admitted = tokio::time::timeout(Duration::from_secs(1), opened.access.begin_write())
        .await
        .expect("admission does not queue behind the transition");
    let status = admitted.expect_err("fails closed");
    // 原因报「切换中」，不是「无法确认版本」（docs/123「第二轮之后仍留给 S10」）。
    assert_eq!(
        status.access,
        FollowerAccess::ReadOnly(ReadOnlyReason::Switching)
    );
    assert_eq!(reason_label(ReadOnlyReason::Switching), "switching");
    assert_eq!(
        opened
            .access
            .try_write_now()
            .map(|_| ())
            .expect_err("background admission")
            .access,
        FollowerAccess::ReadOnly(ReadOnlyReason::Switching)
    );
    assert!(opened.access.background_gate()().is_none());

    drop(in_flight);
    tokio::time::timeout(Duration::from_secs(5), writer)
        .await
        .expect("writer proceeds")
        .expect("join");
    assert!(opened.access.begin_write().await.is_ok());
}

/// 后台写库的许可是真的写许可：持有期间切换要等它。
#[tokio::test]
async fn background_permit_holds_off_the_read_only_switch() {
    let fx = DesktopDb::new("background-permit");
    let opened = open(&fx);
    let permit = opened.access.background_gate()().expect("permit");
    set_version(&fx.path, LATEST_SCHEMA_VERSION + 1);
    let access = opened.access.clone();
    let refresh = tokio::spawn(async move { access.refresh().await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !refresh.is_finished(),
        "switch waits for the background write"
    );
    assert!(opened.database.follower_status().unwrap().access == FollowerAccess::ReadWrite);
    drop(permit);
    tokio::time::timeout(Duration::from_secs(5), refresh)
        .await
        .expect("switch completes")
        .expect("join");
    assert!(opened.database.follower_status().unwrap().access != FollowerAccess::ReadWrite);
}

#[tokio::test]
async fn unchanged_access_refresh_does_not_wait_for_writers() {
    let fx = DesktopDb::new("no-wait");
    let opened = open(&fx);
    let _permit = opened.access.begin_write().await.expect("writable");
    let status = tokio::time::timeout(Duration::from_secs(5), opened.access.refresh())
        .await
        .expect("same-access refresh does not block on in-flight writes")
        .expect("restricted");
    assert_eq!(status.access, FollowerAccess::ReadWrite);
}

#[tokio::test]
async fn unrestricted_access_never_gates() {
    let access = DbAccess::unrestricted();
    assert!(!access.is_restricted());
    assert!(access.is_writable());
    assert!(access.status().is_none());
    assert!(access.refresh().await.is_none());
    assert!(access.begin_write().await.expect("ok").is_none());
    assert!((access.background_gate())().is_some());
    let health = access.health_fields();
    assert_eq!(health["dbReadOnly"], false);
}

#[test]
fn companion_access_refuses_a_broader_follower_window() {
    let fx = DesktopDb::new("not-follower");
    let follower = cc_panes_core::repository::Database::open_follower_with(
        &fx.path,
        cc_panes_core::repository::FollowerOptions {
            window: 1..=LATEST_SCHEMA_VERSION,
            when_older: cc_panes_core::repository::WhenOlder::Reject,
            platform: HostPlatform::default(),
        },
    )
    .expect("follower");
    let status = cc_panes_core::repository::FollowerStatus {
        schema_version: follower.schema_version,
        min: 1,
        max: LATEST_SCHEMA_VERSION,
        access: follower.access,
    };
    assert!(DbAccess::companion(
        std::sync::Arc::new(follower.database),
        1..=LATEST_SCHEMA_VERSION,
        status
    )
    .is_err());
}

#[test]
fn health_fields_report_reason_without_paths() {
    let fx = DesktopDb::older("health");
    let opened = open(&fx);
    let fields = opened.access.health_fields();
    assert_eq!(fields["dbReadOnly"], true);
    assert_eq!(fields["dbReadOnlyReason"], "schemaOlder");
    assert_eq!(fields["schemaVersion"], LATEST_SCHEMA_VERSION - 1);
    assert!(!fields
        .to_string()
        .contains(&fx.root.to_string_lossy().to_string()));
}

/// 库在窗口内，但进程写不了文件（SQLite 静默给只读句柄）：按只读处理，不放开写。
#[cfg(unix)]
#[test]
fn in_window_but_unwritable_file_is_read_only() {
    use std::os::unix::fs::PermissionsExt;
    let fx = DesktopDb::new("unwritable");
    let mut perms = std::fs::metadata(&fx.path).expect("meta").permissions();
    perms.set_mode(0o444);
    std::fs::set_permissions(&fx.path, perms).expect("chmod");
    let opened = open(&fx);
    assert_eq!(
        access_of(&opened),
        FollowerAccess::ReadOnly(ReadOnlyReason::FileNotWritable)
    );
    assert!(!opened.access.is_writable());
    let mut perms = std::fs::metadata(&fx.path).expect("meta").permissions();
    perms.set_mode(0o644);
    std::fs::set_permissions(&fx.path, perms).expect("chmod back");
}
