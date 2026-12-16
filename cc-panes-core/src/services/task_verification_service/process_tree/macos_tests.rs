use super::*;

#[test]
fn only_a_complete_group_of_finished_members_is_accepted() {
    assert!(all_members_finished(10, &[10, 11], |_| Ok(Some((10, libc::SZOMB)))).unwrap());
    assert!(!all_members_finished(10, &[], |_| unreachable!()).unwrap());
    assert!(!all_members_finished(10, &[11], |_| unreachable!()).unwrap());
    assert!(all_members_finished(10, &[10], |_| unreachable!()).unwrap());
    assert!(!all_members_finished(10, &[10, 11], |_| Ok(Some((20, libc::SZOMB)))).unwrap());
    assert!(!all_members_finished(10, &[10, 11], |pid| {
        Ok(Some((10, if pid == 10 { libc::SZOMB } else { libc::SRUN })))
    })
    .unwrap());
    assert!(all_members_finished(10, &[10, 11], |pid| {
        Ok((pid == 10).then_some((10, libc::SZOMB)))
    })
    .unwrap());
}

#[test]
fn inspection_and_permission_errors_are_not_success() {
    let denied = || io::Error::from_raw_os_error(libc::EPERM);
    assert!(all_members_finished(10, &[10, 11], |_| Err(denied())).is_err());
    assert!(!confirmed_finished_group(&denied(), false, -1));
    assert!(!confirmed_finished_group(&denied(), true, -1));
    assert!(!confirmed_finished_group(
        &io::Error::from_raw_os_error(libc::EACCES),
        true,
        -1
    ));
}

#[test]
fn owned_exited_shell_is_confirmed_without_reaping() {
    use std::os::unix::process::CommandExt;
    let mut child = std::process::Command::new("/bin/sh")
        .args(["-c", "exit 0"])
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = child.id();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let observed = loop {
        if super::super::observe_child(pid).unwrap() {
            break true;
        }
        if std::time::Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let confirmed = observed
        && confirmed_finished_group(&io::Error::from_raw_os_error(libc::EPERM), true, pid as i32);
    let members = group_members(pid as i32);
    let state = process_status(pid as i32);
    // Always collect the owned fixture before asserting, including on failure.
    let _ = child.kill();
    let status = child.wait().unwrap();
    assert!(observed);
    assert!(confirmed, "group members: {members:?}, leader: {state:?}");
    assert!(status.success());
}
