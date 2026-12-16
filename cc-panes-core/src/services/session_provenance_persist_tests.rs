use super::*;
use crate::models::TerminalSessionProvenance;
use crate::repository::Database;
use crate::services::terminal_service::SessionOutput;
use crate::services::SessionStatusInfo;
use crate::utils::AppPaths;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct FakeBackend {
    claims: bool,
    provenance: HashMap<String, TerminalSessionProvenance>,
    provenance_error: Option<String>,
    killed: Mutex<Vec<String>>,
    released: Mutex<Vec<String>>,
}

impl TerminalBackend for FakeBackend {
    fn create_session(&self, _request: CreateSessionRequest) -> AppResult<String> {
        Ok("unused".to_string())
    }
    fn write(&self, _session_id: &str, _data: &str) -> AppResult<()> {
        Ok(())
    }
    fn submit_text_to_session(&self, _session_id: &str, _text: &str) -> AppResult<()> {
        Ok(())
    }
    fn resize(&self, _session_id: &str, _cols: u16, _rows: u16) -> AppResult<()> {
        Ok(())
    }
    fn kill(&self, session_id: &str) -> AppResult<()> {
        self.killed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(session_id.to_string());
        Ok(())
    }
    fn release_session(&self, session_id: &str) -> AppResult<()> {
        self.released
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(session_id.to_string());
        Ok(())
    }
    fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
        Ok(Vec::new())
    }
    fn get_session_status(&self, _session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
        Ok(None)
    }
    fn get_session_output(
        &self,
        session_id: &str,
        _lines: usize,
    ) -> AppResult<crate::services::terminal_service::SessionOutput> {
        Ok(SessionOutput {
            exited: None,
            retained: None,
            session_id: session_id.to_string(),
            lines: Vec::new(),
        })
    }
    fn get_session_replay_snapshot(
        &self,
        _session_id: &str,
    ) -> AppResult<Option<crate::models::TerminalReplaySnapshot>> {
        Ok(None)
    }
    fn claims_supported(&self) -> bool {
        self.claims
    }
    fn session_provenance(&self, session_id: &str) -> AppResult<Option<TerminalSessionProvenance>> {
        if let Some(error) = &self.provenance_error {
            return Err(AppError::from(error.clone()));
        }
        Ok(self.provenance.get(session_id).cloned())
    }
}

fn provenance(session_id: &str) -> TerminalSessionProvenance {
    TerminalSessionProvenance {
        session_id: session_id.to_string(),
        daemon_generation: 7,
        birth_nonce: format!("nonce-{session_id}"),
        origin_instance_id: Some("inst-1".to_string()),
        origin_layout_id: Some("layout-1".to_string()),
        origin_tab_id: Some("tab-1".to_string()),
        origin_terminal_pane_id: Some("leaf-1".to_string()),
        project_path: "/repo".to_string(),
        runtime_kind: "local".to_string(),
        cli_tool: "claude".to_string(),
        resume_id: None,
        created_at_ms: 1_000,
    }
}

fn request() -> CreateSessionRequest {
    serde_json::from_value(serde_json::json!({
        "projectPath": "/repo",
        "cols": 80,
        "rows": 24,
    }))
    .expect("create request")
}

fn make_service() -> (SessionRestoreService, tempfile::TempDir) {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let app_paths = Arc::new(AppPaths::new(Some(
        tmp.path().to_string_lossy().to_string(),
    )));
    let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
    (SessionRestoreService::new(db, app_paths), tmp)
}

#[test]
fn persist_is_noop_without_claims_support() {
    let (service, _tmp) = make_service();
    let backend = FakeBackend {
        claims: false,
        ..Default::default()
    };
    persist_created_session_or_cleanup(&backend, &service, &request(), "s1", false).expect("no-op");
    assert!(backend
        .killed
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_empty());
    assert!(service
        .list_sessions_missing_provenance()
        .unwrap()
        .is_empty());
}

#[test]
fn persist_writes_provenance_for_claim_capable_backend() {
    let (service, _tmp) = make_service();
    let mut map = HashMap::new();
    map.insert("s1".to_string(), provenance("s1"));
    let backend = FakeBackend {
        claims: true,
        provenance: map,
        ..Default::default()
    };
    persist_created_session_or_cleanup(&backend, &service, &request(), "s1", false)
        .expect("persist");

    let sessions = service.load_sessions().expect("load");
    let saved = sessions
        .iter()
        .find(|s| s.session_id == "s1")
        .expect("observation row");
    assert_eq!(saved.daemon_generation, Some(7));
    assert_eq!(saved.birth_nonce.as_deref(), Some("nonce-s1"));
    assert!(service
        .list_sessions_missing_provenance()
        .unwrap()
        .is_empty());
}

#[test]
fn persist_failure_kills_new_session_and_propagates() {
    let (service, _tmp) = make_service();
    let backend = FakeBackend {
        claims: true,
        provenance_error: Some("daemon offline".to_string()),
        ..Default::default()
    };
    let error = persist_created_session_or_cleanup(&backend, &service, &request(), "s1", false)
        .expect_err("must fail closed");
    assert!(error.to_string().contains("daemon offline"));
    assert_eq!(
        backend
            .killed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_slice(),
        ["s1".to_string()]
    );
}

#[test]
fn persist_failure_releases_reused_session_instead_of_killing() {
    let (service, _tmp) = make_service();
    let backend = FakeBackend {
        claims: true,
        provenance_error: Some("daemon offline".to_string()),
        ..Default::default()
    };
    persist_created_session_or_cleanup(&backend, &service, &request(), "s1", true)
        .expect_err("must fail closed");
    assert!(backend
        .killed
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_empty());
    assert_eq!(
        backend
            .released
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_slice(),
        ["s1".to_string()]
    );
}

#[test]
fn backfill_fills_missing_rows_and_skips_dead_sessions() {
    let (service, _tmp) = make_service();
    // 造两行观测：alive 在 daemon 里查得到凭证，dead 查不到。
    let mut alive = crate::models::SavedSession::from_creation(&request(), &provenance("alive"))
        .expect("saved");
    alive.session_id = "alive".to_string();
    let mut dead =
        crate::models::SavedSession::from_creation(&request(), &provenance("dead")).expect("saved");
    dead.session_id = "dead".to_string();
    service.save_sessions(&[alive, dead]).expect("save");
    assert_eq!(service.list_sessions_missing_provenance().unwrap().len(), 2);

    let mut map = HashMap::new();
    map.insert("alive".to_string(), provenance("alive"));
    let backend = FakeBackend {
        claims: true,
        provenance: map,
        ..Default::default()
    };
    let report = backfill_missing_provenance(&backend, &service).expect("backfill");
    assert_eq!(report.missing, 2);
    assert_eq!(report.backfilled, 1);
    assert_eq!(report.skipped_dead, 1);
    assert_eq!(report.failed, 0);

    // 幂等：第二次只剩死会话那行，且不再重复写入。
    let second = backfill_missing_provenance(&backend, &service).expect("backfill again");
    assert_eq!(second.missing, 1);
    assert_eq!(second.backfilled, 0);
    assert_eq!(second.skipped_dead, 1);
}

/// 幂等加强：已有凭证行**绝不被覆盖**，且连续两轮报告逐字段相同。
///
/// 覆盖是真实风险：daemon 重启后会给同一 session id 发**新世代**的凭证
/// （daemon_generation / birth_nonce 都变）。若回填不看「是否已有行」而
/// 一律写入，重启一次就把存量会话的出生凭证换成新世代的——身份核对随即
/// 全部通过，identity-mismatch 这道防线等于形同虚设，接管到错误的 PTY 也
/// 不会被拦。这条用「daemon 改口」的场景把不覆盖钉住。
#[test]
fn backfill_never_overwrites_existing_provenance_rows() {
    let (service, _tmp) = make_service();
    let mut alive = crate::models::SavedSession::from_creation(&request(), &provenance("alive"))
        .expect("saved");
    alive.session_id = "alive".to_string();
    service.save_sessions(&[alive]).expect("save");

    let mut map = HashMap::new();
    map.insert("alive".to_string(), provenance("alive"));
    let mut backend = FakeBackend {
        claims: true,
        provenance: map,
        ..Default::default()
    };

    let first = backfill_missing_provenance(&backend, &service).expect("backfill");
    assert_eq!(first.backfilled, 1);

    let stored = |service: &SessionRestoreService| {
        let sessions = service.load_sessions().expect("load");
        let row = sessions
            .iter()
            .find(|s| s.session_id == "alive")
            .expect("row")
            .clone();
        (row.daemon_generation, row.birth_nonce)
    };
    let after_first = stored(&service);
    assert_eq!(after_first, (Some(7), Some("nonce-alive".to_string())));

    // daemon 重启：同一 session id 改口报新世代的凭证。
    let mut rebirth = provenance("alive");
    rebirth.daemon_generation = 99;
    rebirth.birth_nonce = "nonce-rebirth".to_string();
    backend.provenance.insert("alive".to_string(), rebirth);

    let second = backfill_missing_provenance(&backend, &service).expect("second backfill");
    let third = backfill_missing_provenance(&backend, &service).expect("third backfill");

    assert_eq!(
        second, third,
        "连续两轮回填的报告必须逐字段相同（稳定不动点）"
    );
    assert_eq!(
        second,
        ProvenanceBackfillReport {
            missing: 0,
            backfilled: 0,
            skipped_dead: 0,
            failed: 0,
        },
        "已补齐的库上再跑必须整体 no-op"
    );
    assert_eq!(
        stored(&service),
        after_first,
        "已有凭证行被 daemon 的新世代凭证覆盖了——identity-mismatch 防线会因此形同虚设"
    );
}

/// 死会话不该被反复计成失败，且报告在多轮之间稳定（不动点）。
/// 回填跑在启动路径上，报告抖动会让「上次启动到底补没补上」无从判断。
#[test]
fn backfill_report_is_stable_across_consecutive_runs_with_dead_sessions() {
    let (service, _tmp) = make_service();
    let mut dead =
        crate::models::SavedSession::from_creation(&request(), &provenance("dead")).expect("saved");
    dead.session_id = "dead".to_string();
    service.save_sessions(&[dead]).expect("save");

    let backend = FakeBackend {
        claims: true,
        ..Default::default()
    };

    let first = backfill_missing_provenance(&backend, &service).expect("first");
    let second = backfill_missing_provenance(&backend, &service).expect("second");

    assert_eq!(first, second, "死会话轮次之间报告必须一致");
    assert_eq!(
        first,
        ProvenanceBackfillReport {
            missing: 1,
            backfilled: 0,
            skipped_dead: 1,
            failed: 0,
        },
        "daemon 查不到凭证 = 死会话（skipped_dead），不是失败（failed）"
    );
}

#[test]
fn backfill_is_noop_without_claims_support() {
    let (service, _tmp) = make_service();
    let backend = FakeBackend::default();
    assert_eq!(
        backfill_missing_provenance(&backend, &service).expect("noop"),
        ProvenanceBackfillReport::default()
    );
}
