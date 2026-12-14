//! `save_spec_content`：元数据和文件一起成败（Codex S2 第一轮第 2 条、第二轮第 11 条）。
//! 顺序是「事务内刷新 updated_at → 原子写文件 → 提交」。

use super::*;
use crate::repository::{
    Database, FollowerOptions, HostPlatform, SpecRepository, TodoRepository, WhenOlder,
    LATEST_SCHEMA_VERSION,
};

fn service(db: Arc<Database>) -> SpecService {
    let todo = Arc::new(TodoService::new(Arc::new(TodoRepository::new(db.clone()))));
    SpecService::new(Arc::new(SpecRepository::new(db)), todo)
}

#[test]
fn save_content_reports_a_failed_metadata_update_and_leaves_the_file_alone() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project_dir = dir.path().join("project");
    std::fs::create_dir_all(&project_dir).expect("project");
    let project = project_dir.to_string_lossy().to_string();
    let db_path = dir.path().join("data.db");
    let writer = Arc::new(Database::new(db_path.clone()).expect("db"));
    let spec = service(writer.clone())
        .create_spec(CreateSpecRequest {
            project_path: project.clone(),
            title: "Save Probe".to_string(),
            tasks: None,
        })
        .expect("create");
    let file = project_dir
        .join(".ccpanes")
        .join("specs")
        .join(&spec.file_name);
    let before = std::fs::read_to_string(&file).expect("spec file");

    // 库比窗口新 → 只读 follower：元数据更新必失败。
    let read_only = Database::open_follower_with(
        &db_path,
        FollowerOptions {
            window: 1..=LATEST_SCHEMA_VERSION - 1,
            when_older: WhenOlder::Reject,
            platform: HostPlatform::default(),
        },
    )
    .expect("open read-only follower");
    assert!(read_only.is_read_only());
    let error = service(Arc::new(read_only.database))
        .save_spec_content(&project, &spec.id, "overwritten")
        .expect_err("metadata update failure must surface");
    assert!(error.message().contains("metadata"), "{}", error.message());
    assert_eq!(std::fs::read_to_string(&file).expect("spec file"), before);

    service(writer)
        .save_spec_content(&project, &spec.id, "saved")
        .expect("writable save");
    assert_eq!(std::fs::read_to_string(&file).expect("spec file"), "saved");
}

struct Fixture {
    _dir: tempfile::TempDir,
    project: String,
    db: Arc<Database>,
    service: SpecService,
    spec: SpecEntry,
    file: std::path::PathBuf,
}

/// 建一个项目 + spec。
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("temp dir");
    let project_dir = dir.path().join("project");
    std::fs::create_dir_all(&project_dir).expect("project");
    let project = project_dir.to_string_lossy().to_string();
    let db = Arc::new(Database::new(dir.path().join("data.db")).expect("db"));
    let service = service(db.clone());
    let spec = service
        .create_spec(CreateSpecRequest {
            project_path: project.clone(),
            title: "Save Probe".to_string(),
            tasks: None,
        })
        .expect("create");
    let file = project_dir
        .join(".ccpanes")
        .join("specs")
        .join(&spec.file_name);
    Fixture {
        _dir: dir,
        project,
        db,
        service,
        spec,
        file,
    }
}

/// 文件写不成（目标位置被目录占了，rename 失败）：元数据回滚，不留临时文件。
#[test]
fn failed_file_write_rolls_the_metadata_back() {
    let Fixture {
        _dir,
        project,
        db,
        service,
        spec,
        file,
    } = fixture();
    std::fs::remove_file(&file).expect("remove spec file");
    std::fs::create_dir(&file).expect("block the path with a directory");
    let stamp = "2000-01-01T00:00:00+00:00";
    db.connection()
        .expect("conn")
        .execute(
            "UPDATE specs SET updated_at = ?1 WHERE id = ?2",
            [stamp, spec.id.as_str()],
        )
        .expect("pin updated_at");

    let error = service
        .save_spec_content(&project, &spec.id, "lost")
        .expect_err("file write must fail");
    assert!(error.message().contains("spec file"), "{}", error.message());
    let entry = service.get_spec_entry(&spec.id).expect("entry");
    assert_eq!(entry.updated_at, stamp, "metadata must not be committed");
    let leftovers: Vec<_> = std::fs::read_dir(file.parent().expect("specs dir"))
        .expect("list")
        .map(|e| e.expect("entry").file_name())
        .filter(|name| name.to_string_lossy().contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

/// 文件是整体替换（临时文件 + rename），不是原地截断重写：旧 inode 上的内容不变。
#[cfg(unix)]
#[test]
fn save_replaces_the_file_atomically() {
    use std::os::unix::fs::MetadataExt;
    let Fixture {
        _dir,
        project,
        service,
        spec,
        file,
        ..
    } = fixture();
    let before = std::fs::read_to_string(&file).expect("spec file");
    let old = std::fs::File::open(&file).expect("hold the old file");
    let old_inode = old.metadata().expect("meta").ino();

    service
        .save_spec_content(&project, &spec.id, "saved")
        .expect("save");
    assert_eq!(std::fs::read_to_string(&file).expect("spec file"), "saved");
    assert_ne!(std::fs::metadata(&file).expect("meta").ino(), old_inode);
    let mut held = String::new();
    std::io::Read::read_to_string(&mut &old, &mut held).expect("read old inode");
    assert_eq!(held, before, "the old file was rewritten in place");
}
