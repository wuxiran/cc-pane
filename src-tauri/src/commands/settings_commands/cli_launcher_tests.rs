use super::*;
use std::path::PathBuf;

struct ProbeProcess(PathBuf);

impl ProbeProcess {
    fn pid(&self) -> Option<i32> {
        std::fs::read_to_string(&self.0).ok()?.trim().parse().ok()
    }

    async fn assert_reaped(&self) {
        let pid = self.pid().expect("probe must record its PID");
        tokio::time::timeout(Duration::from_secs(2), async {
            // SAFETY: signal zero only probes existence of our isolated child.
            while unsafe { libc::kill(pid, 0) } == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("probe must be reaped");
        // Disarm cleanup after observing exit, before the OS can reuse the PID.
        std::fs::remove_file(&self.0).unwrap();
    }
}

impl Drop for ProbeProcess {
    fn drop(&mut self) {
        if let Some(pid) = self.pid() {
            // SAFETY: the PID was written by this test's isolated child.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
}

fn shell_args(script: &str, pid_file: Option<&ProbeProcess>) -> Option<Vec<String>> {
    let mut args = vec!["-c".into(), script.into(), "ccpanes-probe-test".into()];
    if let Some(process) = pid_file {
        args.push(process.0.to_string_lossy().into_owned());
    }
    Some(args)
}

#[tokio::test]
async fn drains_both_pipes_while_process_is_running() {
    let result = probe(
        "/bin/sh".into(),
        shell_args(
            "printf '%262144s' 'version 1.0'; printf '%262144s' 'diagnostic' >&2",
            None,
        ),
        Duration::from_secs(3),
    )
    .await;
    assert_eq!(result.unwrap(), "version 1.0");
}

#[tokio::test]
async fn rejects_excessive_output_without_waiting_for_process_exit() {
    let result = probe(
        "/bin/sh".into(),
        shell_args("printf '%524289s' x; exec /bin/sleep 30", None),
        Duration::from_secs(3),
    )
    .await;
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("output limit exceeded"));
}

#[tokio::test]
async fn deadline_includes_pipes_inherited_by_a_descendant() {
    let temp = tempfile::tempdir().unwrap();
    let descendant = ProbeProcess(temp.path().join("descendant.pid"));
    let result = probe(
        "/bin/sh".into(),
        shell_args(
            "/bin/sleep 30 & printf '%s' \"$!\" > \"$1\"",
            Some(&descendant),
        ),
        Duration::from_millis(200),
    )
    .await;
    assert!(result.unwrap_err().to_string().contains("timed out"));
    assert!(descendant.pid().is_some());
}

#[tokio::test]
async fn deadline_kills_and_reaps_the_probe() {
    let temp = tempfile::tempdir().unwrap();
    let process = ProbeProcess(temp.path().join("probe.pid"));
    let result = probe(
        "/bin/sh".into(),
        shell_args(
            "printf '%s' \"$$\" > \"$1\"; exec /bin/sleep 30",
            Some(&process),
        ),
        Duration::from_millis(200),
    )
    .await;
    assert!(result.unwrap_err().to_string().contains("timed out"));
    process.assert_reaped().await;
}

#[tokio::test]
async fn cancelling_probe_kills_and_reaps_its_child() {
    let temp = tempfile::tempdir().unwrap();
    let process = ProbeProcess(temp.path().join("probe.pid"));
    let task = tokio::spawn(probe(
        "/bin/sh".into(),
        shell_args(
            "printf '%s' \"$$\" > \"$1\"; exec /bin/sleep 30",
            Some(&process),
        ),
        Duration::from_secs(30),
    ));
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if process.pid().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    process.assert_reaped().await;
}
