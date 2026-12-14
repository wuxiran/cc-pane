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
    dir: tempfile::TempDir,
    project_dir: PathBuf,
    project: String,
    db: Arc<Database>,
    service: SpecService,
    spec: SpecEntry,
    file: PathBuf,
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
