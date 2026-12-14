//! `save_spec_content`：文件和 `updated_at` 一起成败。
//!
//! 顺序：事务里刷新 `updated_at`（行必须存在，顺带读出文件位置）→ 原子替换文件 → 提交。
//! 文件写入沿用原来 `std::fs::write` 用户依赖的语义：不建父目录、写穿符号链接、
//! 长文件名照样能存、保留权限。

use super::*;
use crate::repository::{Database, SpecRepository, TodoRepository};

fn service(db: Arc<Database>) -> SpecService {
    let todo = Arc::new(TodoService::new(Arc::new(TodoRepository::new(db.clone()))));
    SpecService::new(Arc::new(SpecRepository::new(db)), todo)
}

struct Fixture {
    project_dir: PathBuf,
    project: String,
    db: Arc<Database>,
    service: SpecService,
    spec: SpecEntry,
    file: PathBuf,
    /// 最后声明、最后 drop：库和服务先释放，再删临时目录（Windows 上文件占用会删不掉）。
    dir: tempfile::TempDir,
}

fn fixture_titled(title: &str) -> Fixture {
    let dir = tempfile::tempdir().expect("temp dir");
    let project_dir = dir.path().join("project");
    std::fs::create_dir_all(&project_dir).expect("project");
    let project = project_dir.to_string_lossy().to_string();
    let db_path = dir.path().join("data.db");
    let db = Arc::new(Database::new(db_path).expect("db"));
    let service = service(db.clone());
    let spec = service
        .create_spec(CreateSpecRequest {
            project_path: project.clone(),
            title: title.to_string(),
            tasks: None,
        })
        .expect("create");
    let file = project_dir
        .join(".ccpanes")
        .join("specs")
        .join(&spec.file_name);
    Fixture {
        dir,
        project_dir,
        project,
        db,
        service,
        spec,
        file,
    }
}

fn fixture() -> Fixture {
    fixture_titled("Save Probe")
}

const PINNED: &str = "2000-01-01T00:00:00+00:00";

fn pin_updated_at(db: &Database, id: &str) {
    db.connection()
        .expect("conn")
        .execute(
            "UPDATE specs SET updated_at = ?1 WHERE id = ?2",
            [PINNED, id],
        )
        .expect("pin updated_at");
}

fn updated_at(db: &Database, id: &str) -> String {
    db.connection()
        .expect("conn")
        .query_row("SELECT updated_at FROM specs WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .expect("updated_at")
}

fn block_metadata_updates(db: &Database) {
    db.connection()
        .expect("conn")
        .execute_batch(
            "CREATE TRIGGER block_spec_updates BEFORE UPDATE ON specs \
             BEGIN SELECT RAISE(ABORT, 'spec metadata is not writable'); END;",
        )
        .expect("install trigger");
}

fn unblock_metadata_updates(db: &Database) {
    db.connection()
        .expect("conn")
        .execute_batch("DROP TRIGGER block_spec_updates;")
        .expect("drop trigger");
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("list")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// 原 bug：库写不进去时 `let _ = update(...)` 吞掉错误、照样返回成功，文件却已经被改了。
#[test]
fn save_reports_an_unwritable_database_and_leaves_the_file_alone() {
    let f = fixture();
    let before = std::fs::read_to_string(&f.file).expect("spec file");

    // 元数据写不进去（真实场景：库只读、锁超时）。触发器让 UPDATE 失败，读不受影响。
    block_metadata_updates(&f.db);
    let error = f
        .service
        .save_spec_content(&f.project, &f.spec.id, "overwritten")
        .expect_err("metadata update failure must surface");
    assert!(error.message().contains("metadata"), "{}", error.message());
    assert_eq!(std::fs::read_to_string(&f.file).expect("spec file"), before);

    unblock_metadata_updates(&f.db);
    f.service
        .save_spec_content(&f.project, &f.spec.id, "saved")
        .expect("writable save");
    assert_eq!(
        std::fs::read_to_string(&f.file).expect("spec file"),
        "saved"
    );
}

/// 原 bug 的另一半：`fs::write` 原地截断重写，写到一半失败会留下残缺文件。
/// 现在是整体替换：旧 inode 上的内容不变，路径指向新文件。
#[cfg(unix)]
#[test]
fn save_replaces_the_file_instead_of_rewriting_it_in_place() {
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;
    let f = fixture();
    let before = std::fs::read_to_string(&f.file).expect("spec file");
    let mut old = std::fs::File::open(&f.file).expect("hold the old file");
    let old_inode = old.metadata().expect("meta").ino();
    pin_updated_at(&f.db, &f.spec.id);

    f.service
        .save_spec_content(&f.project, &f.spec.id, "replaced")
        .expect("save");

    let mut seen = String::new();
    old.read_to_string(&mut seen).expect("read old");
    assert_eq!(seen, before, "the old file was not truncated in place");
    assert_ne!(std::fs::metadata(&f.file).expect("meta").ino(), old_inode);
    assert_eq!(
        std::fs::read_to_string(&f.file).expect("spec file"),
        "replaced"
    );
    assert_ne!(updated_at(&f.db, &f.spec.id), PINNED, "metadata committed");
    assert_eq!(
        names_in(f.file.parent().expect("dir")),
        vec![f.spec.file_name.clone()]
    );
}

#[test]
fn save_of_a_missing_spec_row_is_spec_not_found_and_writes_nothing() {
    let f = fixture();
    let error = f
        .service
        .save_spec_content(&f.project, "no-such-spec", "x")
        .expect_err("missing row");
    assert_eq!(error.code(), Some(EC::SPEC_NOT_FOUND));
    assert_eq!(
        names_in(f.file.parent().expect("dir")),
        vec![f.spec.file_name.clone()]
    );
}

/// 文件写不成（目标位置被目录占了，rename 失败）：元数据回滚，不留暂存文件。
#[test]
fn failed_file_write_rolls_the_metadata_back_and_cleans_staging() {
    let f = fixture();
    std::fs::remove_file(&f.file).expect("remove spec file");
    std::fs::create_dir(&f.file).expect("block the path with a directory");
    pin_updated_at(&f.db, &f.spec.id);

    let error = f
        .service
        .save_spec_content(&f.project, &f.spec.id, "lost")
        .expect_err("file write must fail");
    assert!(error.message().contains("spec file"), "{}", error.message());
    assert_eq!(updated_at(&f.db, &f.spec.id), PINNED, "not committed");
    assert_eq!(
        names_in(f.file.parent().expect("dir")),
        vec![f.spec.file_name.clone()]
    );
}

/// 项目被移走：保存报错，不能把旧目录建回来，元数据不前进。
#[test]
fn save_into_a_moved_project_errors_without_recreating_it() {
    let f = fixture();
    pin_updated_at(&f.db, &f.spec.id);
    let moved_to = f.dir.path().join("project-moved");
    std::fs::rename(&f.project_dir, &moved_to).expect("move project");

    f.service
        .save_spec_content(&f.project, &f.spec.id, "lost")
        .expect_err("missing directory");

    assert!(!f.project_dir.exists(), "old project directory recreated");
    assert_eq!(updated_at(&f.db, &f.spec.id), PINNED, "not committed");
}

/// spec 文件是符号链接：写进链接指向的文件，链接保留。
#[cfg(unix)]
#[test]
fn save_writes_through_a_symlinked_spec_and_keeps_the_link() {
    let f = fixture();
    let shared = f.dir.path().join("shared");
    std::fs::create_dir(&shared).expect("shared dir");
    let real = shared.join("real.spec.md");
    std::fs::rename(&f.file, &real).expect("move spec out");
    std::os::unix::fs::symlink(&real, &f.file).expect("link");

    f.service
        .save_spec_content(&f.project, &f.spec.id, "through the link")
        .expect("save");

    let meta = std::fs::symlink_metadata(&f.file).expect("link meta");
    assert!(
        meta.file_type().is_symlink(),
        "link replaced by a regular file"
    );
    assert_eq!(
        std::fs::read_to_string(&real).expect("real"),
        "through the link"
    );
    assert_eq!(names_in(&shared), vec!["real.spec.md"]);
}

/// 悬空的符号链接：报错，不建目标、不动链接、元数据不前进。
#[cfg(unix)]
#[test]
fn save_through_a_dangling_symlink_errors() {
    let f = fixture();
    pin_updated_at(&f.db, &f.spec.id);
    std::fs::remove_file(&f.file).expect("remove spec");
    let gone = f.dir.path().join("gone").join("real.spec.md");
    std::os::unix::fs::symlink(&gone, &f.file).expect("dangling link");

    f.service
        .save_spec_content(&f.project, &f.spec.id, "x")
        .expect_err("dangling link");

    assert!(std::fs::symlink_metadata(&f.file)
        .expect("link")
        .file_type()
        .is_symlink());
    assert!(!f.dir.path().join("gone").exists());
    assert_eq!(updated_at(&f.db, &f.spec.id), PINNED, "not committed");
}

/// 文件名正好 255 字节的 spec（长标题）照样能存：暂存文件名与目标文件名长度无关。
#[test]
fn save_works_for_a_spec_with_a_255_byte_file_name() {
    let title = "a".repeat(255 - ".spec.md".len());
    let f = fixture_titled(&title);
    assert_eq!(f.spec.file_name.len(), 255);

    f.service
        .save_spec_content(&f.project, &f.spec.id, "long name saved")
        .expect("save");

    assert_eq!(
        std::fs::read_to_string(&f.file).expect("spec file"),
        "long name saved"
    );
    assert_eq!(
        names_in(f.file.parent().expect("dir")),
        vec![f.spec.file_name.clone()]
    );
}

#[cfg(unix)]
#[test]
fn save_keeps_the_file_mode() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture();
    std::fs::set_permissions(&f.file, std::fs::Permissions::from_mode(0o640)).expect("chmod");

    f.service
        .save_spec_content(&f.project, &f.spec.id, "mode kept")
        .expect("save");

    let mode = std::fs::metadata(&f.file)
        .expect("meta")
        .permissions()
        .mode()
        & 0o7777;
    assert_eq!(mode, 0o640);
}

/// 归档的 spec 存在 `archived/` 下，照样能存。
#[test]
fn save_of_an_archived_spec_writes_the_archived_file() {
    let f = fixture();
    let archived = f
        .service
        .update_spec(
            &f.spec.id,
            UpdateSpecRequest {
                status: Some(SpecStatus::Archived),
                ..Default::default()
            },
        )
        .expect("archive");
    let archived_file = f
        .file
        .parent()
        .expect("dir")
        .join("archived")
        .join(&archived.file_name);

    f.service
        .save_spec_content(&f.project, &f.spec.id, "archived edit")
        .expect("save");

    assert_eq!(
        std::fs::read_to_string(&archived_file).expect("archived file"),
        "archived edit"
    );
}

#[cfg(unix)]
fn running_as_root() -> bool {
    // SAFETY: geteuid 没有前置条件，不会失败。
    unsafe { libc::geteuid() == 0 }
}

/// 只读的 spec：原来 `fs::write` 报错，现在同样报错，文件、权限、元数据都不动。
#[cfg(unix)]
#[test]
fn save_refuses_a_read_only_spec_file() {
    use std::os::unix::fs::PermissionsExt;
    if running_as_root() {
        return;
    }
    let f = fixture();
    let before = std::fs::read_to_string(&f.file).expect("spec file");
    std::fs::set_permissions(&f.file, std::fs::Permissions::from_mode(0o444)).expect("chmod");
    pin_updated_at(&f.db, &f.spec.id);

    f.service
        .save_spec_content(&f.project, &f.spec.id, "overwritten")
        .expect_err("read-only spec");

    assert_eq!(std::fs::read_to_string(&f.file).expect("spec file"), before);
    let mode = std::fs::metadata(&f.file)
        .expect("meta")
        .permissions()
        .mode()
        & 0o7777;
    assert_eq!(mode, 0o444);
    assert_eq!(updated_at(&f.db, &f.spec.id), PINNED, "not committed");
    assert_eq!(
        names_in(f.file.parent().expect("dir")),
        vec![f.spec.file_name.clone()]
    );
}

/// spec 路径上是 FIFO（经符号链接）或 socket：报错，不拿普通文件顶掉。
#[cfg(unix)]
#[test]
fn save_refuses_a_non_regular_spec_path() {
    use std::os::unix::fs::FileTypeExt;
    let f = fixture();
    pin_updated_at(&f.db, &f.spec.id);
    std::fs::remove_file(&f.file).expect("remove spec");
    let fifo = f.dir.path().join("pipe");
    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo");
    assert!(status.success());
    std::os::unix::fs::symlink(&fifo, &f.file).expect("link to fifo");

    f.service
        .save_spec_content(&f.project, &f.spec.id, "x")
        .expect_err("fifo behind a link");
    assert!(std::fs::symlink_metadata(&fifo)
        .expect("fifo")
        .file_type()
        .is_fifo());

    std::fs::remove_file(&f.file).expect("remove link");
    let _listener = std::os::unix::net::UnixListener::bind(&f.file).expect("socket");
    f.service
        .save_spec_content(&f.project, &f.spec.id, "x")
        .expect_err("socket");
    assert!(std::fs::symlink_metadata(&f.file)
        .expect("socket")
        .file_type()
        .is_socket());
    assert_eq!(updated_at(&f.db, &f.spec.id), PINNED, "not committed");
}

/// 行为差异（有意）：悬空链接即使链接目标的父目录存在也报错。原来 `fs::write`
/// 会顺着链接新建目标文件；现在要先能解析链接。
#[cfg(unix)]
#[test]
fn save_through_a_dangling_symlink_with_an_existing_parent_errors() {
    let f = fixture();
    pin_updated_at(&f.db, &f.spec.id);
    std::fs::remove_file(&f.file).expect("remove spec");
    let missing = f.dir.path().join("real.spec.md");
    std::os::unix::fs::symlink(&missing, &f.file).expect("dangling link");

    f.service
        .save_spec_content(&f.project, &f.spec.id, "x")
        .expect_err("dangling link");

    assert!(!missing.exists());
    assert!(std::fs::symlink_metadata(&f.file)
        .expect("link")
        .file_type()
        .is_symlink());
    assert_eq!(updated_at(&f.db, &f.spec.id), PINNED, "not committed");
}

/// Codex S2b 复审 MUST-FIX 3：回收打勾写库失败时（例如随附 web 的库刚变只读），
/// `sync_tasks` 必须报错且不重写文件，不能按旧状态把已打的勾抹掉。
#[test]
fn sync_tasks_fails_without_rewriting_when_reclaiming_a_checkbox_fails() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project_dir = dir.path().join("project");
    std::fs::create_dir_all(&project_dir).expect("project");
    let project = project_dir.to_string_lossy().to_string();
    let db = Arc::new(Database::new(dir.path().join("data.db")).expect("db"));
    let service = service(db.clone());
    let spec = service
        .create_spec(CreateSpecRequest {
            project_path: project.clone(),
            title: "Sync Probe".to_string(),
            tasks: Some(vec!["alpha".to_string(), "beta".to_string()]),
        })
        .expect("create");
    let file = project_dir
        .join(".ccpanes")
        .join("specs")
        .join(&spec.file_name);
    let original = std::fs::read_to_string(&file).expect("read");
    assert!(original.contains("- [ ] alpha"), "{original}");
    let checked = original.replace("- [ ] alpha", "- [x] alpha");
    std::fs::write(&file, &checked).expect("check alpha");

    db.connection()
        .expect("conn")
        .execute_batch(
            "CREATE TRIGGER block_subtask_updates BEFORE UPDATE ON todo_subtasks \
             BEGIN SELECT RAISE(ABORT, 'subtasks are not writable'); END;",
        )
        .expect("install trigger");
    assert!(service.sync_tasks(&project, &spec.id).is_err());
    assert_eq!(
        std::fs::read_to_string(&file).expect("read"),
        checked,
        "spec file must not be rewritten from stale state"
    );

    db.connection()
        .expect("conn")
        .execute_batch("DROP TRIGGER block_subtask_updates;")
        .expect("drop trigger");
    service.sync_tasks(&project, &spec.id).expect("sync");
    let synced = std::fs::read_to_string(&file).expect("read");
    assert!(synced.contains("- [x] alpha"), "{synced}");
    assert!(synced.contains("- [ ] beta"), "{synced}");
    drop(service);
    drop(db);
}
