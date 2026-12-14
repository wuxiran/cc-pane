//! `delete_spec` / 归档的库与文件顺序（docs/123「留给 S10」）。
//!
//! - 删除：先在事务里删记录和关联 Todo，提交后才删文件；库删不掉时文件和 Todo 都不动。
//! - 归档：一个事务里先写库、再挪文件、最后提交。库写不进去时文件不动；挪完之后失败时
//!   把文件挪回去，但原路径上已经有新文件时绝不覆盖。

use super::*;
use crate::repository::{Database, SpecRepository, TodoRepository};

struct Fixture {
    project_dir: PathBuf,
    project: String,
    db: Arc<Database>,
    service: SpecService,
    spec: SpecEntry,
    file: PathBuf,
    /// 最后 drop：库和服务先释放，再删临时目录。
    _dir: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("temp dir");
    let project_dir = dir.path().join("project");
    std::fs::create_dir_all(&project_dir).expect("project");
    let project = project_dir.to_string_lossy().to_string();
    let db = Arc::new(Database::new(dir.path().join("data.db")).expect("db"));
    let todo = Arc::new(TodoService::new(Arc::new(TodoRepository::new(db.clone()))));
    let service = SpecService::new(Arc::new(SpecRepository::new(db.clone())), todo);
    let spec = service
        .create_spec(CreateSpecRequest {
            project_path: project.clone(),
            title: "Ordering Probe".to_string(),
            tasks: Some(vec!["first".to_string()]),
        })
        .expect("create");
    let file = project_dir
        .join(".ccpanes")
        .join("specs")
        .join(&spec.file_name);
    Fixture {
        project_dir,
        project,
        db,
        service,
        spec,
        file,
        _dir: dir,
    }
}

fn count(db: &Database, sql: &str, id: &str) -> i64 {
    db.connection()
        .expect("conn")
        .query_row(sql, [id], |row| row.get(0))
        .expect("count")
}

fn exec(db: &Database, sql: &str) {
    db.connection()
        .expect("conn")
        .execute_batch(sql)
        .expect("exec");
}

/// 原 bug：先删 Todo、再删文件，最后删库记录失败——记录还在，文件和 Todo 已经没了。
#[test]
fn delete_that_fails_in_the_database_keeps_the_file_and_the_todo() {
    let f = fixture();
    let todo_id = f.spec.todo_id.clone().expect("spec todo");
    assert!(f.file.exists());

    // 记录删不掉（真实场景：库只读、锁超时）。
    exec(
        &f.db,
        "CREATE TRIGGER block_spec_deletes BEFORE DELETE ON specs \
         BEGIN SELECT RAISE(ABORT, 'spec rows are not deletable'); END;",
    );
    let error = f
        .service
        .delete_spec(&f.project, &f.spec.id)
        .expect_err("database failure must surface");
    assert!(
        error.message().contains("delete spec"),
        "{}",
        error.message()
    );

    assert!(f.file.exists(), "file must stay when the record stays");
    assert_eq!(
        count(
            &f.db,
            "SELECT COUNT(*) FROM specs WHERE id = ?1",
            &f.spec.id
        ),
        1
    );
    assert_eq!(
        count(&f.db, "SELECT COUNT(*) FROM todos WHERE id = ?1", &todo_id),
        1,
        "the todo delete is rolled back with the spec delete"
    );
    assert_eq!(
        count(
            &f.db,
            "SELECT COUNT(*) FROM todo_subtasks WHERE todo_id = ?1",
            &todo_id
        ),
        1
    );

    // 撤掉触发器后正常删除：记录、Todo、子任务、文件都没了。
    exec(&f.db, "DROP TRIGGER block_spec_deletes;");
    f.service
        .delete_spec(&f.project, &f.spec.id)
        .expect("delete");
    assert!(!f.file.exists());
    assert_eq!(
        count(
            &f.db,
            "SELECT COUNT(*) FROM specs WHERE id = ?1",
            &f.spec.id
        ),
        0
    );
    assert_eq!(
        count(&f.db, "SELECT COUNT(*) FROM todos WHERE id = ?1", &todo_id),
        0
    );
    assert_eq!(
        count(
            &f.db,
            "SELECT COUNT(*) FROM todo_subtasks WHERE todo_id = ?1",
            &todo_id
        ),
        0
    );
}

/// 文件删不掉时记录照样删掉、返回成功：留下孤儿文件，而不是孤儿记录。
#[cfg(unix)]
#[test]
fn delete_leaves_an_orphan_file_rather_than_an_orphan_record() {
    use std::os::unix::fs::PermissionsExt;
    if running_as_root() {
        return; // root 无视目录权限，探针无效
    }
    let f = fixture();
    let specs_dir = f.file.parent().expect("specs dir").to_path_buf();
    std::fs::set_permissions(&specs_dir, std::fs::Permissions::from_mode(0o555)).expect("chmod");
    let result = f.service.delete_spec(&f.project, &f.spec.id);
    std::fs::set_permissions(&specs_dir, std::fs::Permissions::from_mode(0o755))
        .expect("chmod back");

    result.expect("record deletion succeeds even if the file cannot be removed");
    assert!(f.file.exists(), "orphan file is left behind");
    assert_eq!(
        count(
            &f.db,
            "SELECT COUNT(*) FROM specs WHERE id = ?1",
            &f.spec.id
        ),
        0
    );
}

#[cfg(unix)]
fn running_as_root() -> bool {
    std::process::Command::new("id")
        .arg("-u")
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim() == "0")
        .unwrap_or(false)
}

/// 原 bug：rename 之后 `let _ =` 吞掉 `file_name` 更新的错误，记录指向不存在的文件。
#[test]
fn archive_that_fails_in_the_database_leaves_the_file_in_place() {
    let f = fixture();
    let before = std::fs::read_to_string(&f.file).expect("spec file");
    exec(
        &f.db,
        "CREATE TRIGGER block_spec_updates BEFORE UPDATE ON specs \
         BEGIN SELECT RAISE(ABORT, 'spec metadata is not writable'); END;",
    );
    f.service
        .update_spec(
            &f.spec.id,
            UpdateSpecRequest {
                title: None,
                status: Some(SpecStatus::Archived),
            },
        )
        .expect_err("database failure must surface");

    assert_eq!(
        std::fs::read_to_string(&f.file).expect("file is back in place"),
        before
    );
    let archived = f
        .project_dir
        .join(".ccpanes")
        .join("specs")
        .join("archived");
    let leftovers: Vec<_> = std::fs::read_dir(&archived)
        .map(|entries| entries.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    let entry = f.service.get_spec_entry(&f.spec.id).expect("entry");
    assert_eq!(entry.file_name, f.spec.file_name);
    assert_ne!(entry.status, SpecStatus::Archived);
    // 记录仍能读到文件。
    assert_eq!(
        f.service
            .get_spec_content(&f.project, &f.spec.id)
            .expect("content"),
        before
    );

    // 撤掉触发器后正常归档：文件在 archived/，记录的文件名、状态一起更新，内容读得到。
    exec(&f.db, "DROP TRIGGER block_spec_updates;");
    let archived_entry = f
        .service
        .update_spec(
            &f.spec.id,
            UpdateSpecRequest {
                title: None,
                status: Some(SpecStatus::Archived),
            },
        )
        .expect("archive");
    assert_eq!(archived_entry.status, SpecStatus::Archived);
    assert!(archived_entry.archived_at.is_some());
    assert!(archived_entry.file_name.ends_with(&f.spec.file_name));
    assert!(!f.file.exists());
    assert!(archived.join(&archived_entry.file_name).exists());
    assert_eq!(
        f.service
            .get_spec_content(&f.project, &f.spec.id)
            .expect("archived content"),
        before
    );
}

fn archive_request() -> UpdateSpecRequest {
    UpdateSpecRequest {
        title: None,
        status: Some(SpecStatus::Archived),
    }
}

fn archived_dir(f: &Fixture) -> PathBuf {
    f.project_dir
        .join(".ccpanes")
        .join("specs")
        .join("archived")
}

fn archived_files(f: &Fixture) -> Vec<PathBuf> {
    std::fs::read_dir(archived_dir(f))
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default()
}

/// 挪完文件之后、提交之前失败：文件挪回原处，记录回滚。
#[test]
fn archive_failing_after_the_rename_moves_the_file_back() {
    let f = fixture();
    let before = std::fs::read_to_string(&f.file).expect("spec file");
    test_hooks::set_after_archive_rename(|| Err("injected commit failure".to_string()));

    let error = f
        .service
        .update_spec(&f.spec.id, archive_request())
        .expect_err("failure after the rename must surface");
    assert!(error.message().contains("injected"), "{}", error.message());
    assert_eq!(
        std::fs::read_to_string(&f.file).expect("moved back"),
        before
    );
    assert!(archived_files(&f).is_empty(), "{:?}", archived_files(&f));
    let entry = f.service.get_spec_entry(&f.spec.id).expect("entry");
    assert_eq!(entry.file_name, f.spec.file_name);
    assert_ne!(entry.status, SpecStatus::Archived);
}

/// Codex R1 HIGH：rename 之后原路径被重新建出来（并发保存、外部编辑器）。回滚不能把归档
/// 文件盖到更新的内容上：新内容保留，归档文件留在 archived/，错误点名两条路径。
#[test]
fn archive_rollback_never_overwrites_a_recreated_original() {
    let f = fixture();
    let before = std::fs::read_to_string(&f.file).expect("spec file");
    let original = f.file.clone();
    test_hooks::set_after_archive_rename(move || {
        std::fs::write(&original, "newer content saved meanwhile").expect("recreate");
        Err("injected commit failure".to_string())
    });

    let error = f
        .service
        .update_spec(&f.spec.id, archive_request())
        .expect_err("failure after the rename must surface");
    let message = error.message().to_string();
    assert_eq!(
        std::fs::read_to_string(&f.file).expect("newer file"),
        "newer content saved meanwhile",
        "the newer content survives"
    );
    let archived = archived_files(&f);
    assert_eq!(archived.len(), 1, "{archived:?}");
    assert_eq!(
        std::fs::read_to_string(&archived[0]).expect("archived copy"),
        before,
        "the archived copy is kept, not lost"
    );
    assert!(message.contains(&f.file.display().to_string()), "{message}");
    assert!(
        message.contains(&archived[0].display().to_string()),
        "{message}"
    );
    let entry = f.service.get_spec_entry(&f.spec.id).expect("entry");
    assert_eq!(entry.file_name, f.spec.file_name, "record rolled back");
}
