use super::*;
use tempfile::{tempdir, TempDir};

struct Fixture {
    _dir: TempDir,
    data: PathBuf,
    config: PathBuf,
    backup: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempdir().unwrap();
    let config = dir.path().join("config.toml");
    fs::write(&config, "api_key = \"sk-secret\"\n").unwrap();
    Fixture {
        data: dir.path().join("data"),
        backup: dir.path().join("config.toml.bak"),
        config,
        _dir: dir,
    }
}

#[test]
fn own_unchanged_backup_is_removed_without_storing_its_content() {
    let f = fixture();
    back_up_once(&f.config, &f.backup, Some(&f.data)).unwrap();
    assert_eq!(fs::read(&f.config).unwrap(), fs::read(&f.backup).unwrap());
    let entries: Vec<_> = fs::read_dir(f.data.join(LEDGER_DIR))
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].contains("sk-secret"));

    assert!(remove_own_backup(&f.data, &f.backup).unwrap());
    assert!(!f.backup.exists());

    // 登记随文件一起失效：之后用户自己放一份同名备份也不会被认成我们的。
    fs::copy(&f.config, &f.backup).unwrap();
    assert!(!remove_own_backup(&f.data, &f.backup).unwrap());
}

#[test]
fn existing_user_backup_is_neither_overwritten_nor_claimed() {
    let f = fixture();
    // 内容与配置相同也不算我们的：我们没写过它。
    for mine in ["mine", "api_key = \"sk-secret\"\n"] {
        fs::write(&f.backup, mine).unwrap();
        back_up_once(&f.config, &f.backup, Some(&f.data)).unwrap();
        assert!(!remove_own_backup(&f.data, &f.backup).unwrap());
        assert_eq!(fs::read_to_string(&f.backup).unwrap(), mine);
    }
}

#[test]
fn backup_changed_after_we_wrote_it_is_kept() {
    let f = fixture();
    back_up_once(&f.config, &f.backup, Some(&f.data)).unwrap();
    fs::write(&f.backup, "edited by the user").unwrap();
    assert!(!remove_own_backup(&f.data, &f.backup).unwrap());
    assert!(f.backup.is_file());
}

#[test]
fn unrecorded_backup_is_kept_and_recording_failure_is_not_an_error() {
    let f = fixture();
    // 数据目录位置上是个文件：登记必然失败，备份仍要写成。
    fs::write(&f.data, "not a directory").unwrap();
    back_up_once(&f.config, &f.backup, Some(&f.data)).unwrap();
    assert!(f.backup.is_file());
    assert!(!remove_own_backup(&f.data, &f.backup).unwrap());
    assert!(f.backup.is_file());
}

#[cfg(unix)]
#[test]
fn backup_keeps_permissions_and_links_are_never_followed() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let f = fixture();
    fs::set_permissions(&f.config, fs::Permissions::from_mode(0o640)).unwrap();

    // 用户放的悬空链接：不能顺着它写出文件。
    let target = f.config.with_file_name("elsewhere");
    symlink(&target, &f.backup).unwrap();
    back_up_once(&f.config, &f.backup, Some(&f.data)).unwrap();
    assert!(!target.exists());
    fs::remove_file(&f.backup).unwrap();

    back_up_once(&f.config, &f.backup, Some(&f.data)).unwrap();
    let mode = fs::metadata(&f.backup).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);

    // 经另一条指向同一目录的路径也能认出来。
    let alias = f.data.with_file_name("alias");
    symlink(f.config.parent().unwrap(), &alias).unwrap();
    assert!(remove_own_backup(&f.data, &alias.join("config.toml.bak")).unwrap());
    assert!(!f.backup.exists());
}
