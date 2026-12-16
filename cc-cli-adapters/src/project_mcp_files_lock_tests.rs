use super::*;

const SHORT: Duration = Duration::from_millis(50);

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let (data, project) = (root.path().join("d"), root.path().join("p"));
    fs::create_dir_all(&project).unwrap();
    (root, data, project)
}

#[test]
fn lock_is_exclusive_and_released_on_drop() {
    let (_root, data, project) = fixture();
    let held = lock_project(&data, "kimi", &project);
    assert!(held.is_held());
    // 另一个句柄（等同另一个进程）拿不到，超时后返回未持锁的守卫而不是挂住
    let started = std::time::Instant::now();
    let contender = lock_project_within(&data, "kimi", &project, SHORT);
    assert!(!contender.is_held());
    assert!(started.elapsed() < Duration::from_secs(5));
    drop(contender);
    drop(held);
    assert!(lock_project_within(&data, "kimi", &project, SHORT).is_held());
}

#[test]
fn lock_is_keyed_by_cli_and_canonical_project() {
    let (_root, data, project) = fixture();
    let _held = lock_project(&data, "kimi", &project);
    // 其他 CLI / 其他目录互不阻塞
    assert!(lock_project_within(&data, "grok", &project, SHORT).is_held());
    let other = project.parent().unwrap().join("q");
    fs::create_dir_all(&other).unwrap();
    assert!(lock_project_within(&data, "kimi", &other, SHORT).is_held());
    // 同一目录换个写法（尾部分隔符、`..`）是同一把锁
    let spelled = project.join("..").join("p").join("");
    assert!(!lock_project_within(&data, "kimi", &spelled, SHORT).is_held());
    // 锁文件落在数据目录，不在项目里
    assert!(locks_dir(&data).is_dir());
    assert_eq!(fs::read_dir(&project).unwrap().count(), 0);
}

#[test]
fn lock_is_released_on_error_return_and_panic() {
    let (_root, data, project) = fixture();
    let failing = || -> Result<()> {
        let _lock = lock_project(&data, "kimi", &project);
        anyhow::bail!("sync failed")
    };
    assert!(failing().is_err());
    assert!(lock_project_within(&data, "kimi", &project, SHORT).is_held());

    let panicked = std::panic::catch_unwind(|| {
        let _lock = lock_project(&data, "kimi", &project);
        panic!("boom");
    });
    assert!(panicked.is_err());
    assert!(lock_project_within(&data, "kimi", &project, SHORT).is_held());
}

#[test]
fn waiter_gets_the_lock_once_the_holder_releases() {
    let (_root, data, project) = fixture();
    let held = lock_project(&data, "kimi", &project);
    std::thread::scope(|scope| {
        let waiter = scope.spawn(|| lock_project(&data, "kimi", &project).is_held());
        std::thread::sleep(Duration::from_millis(100));
        drop(held);
        assert!(waiter.join().unwrap());
    });
}
