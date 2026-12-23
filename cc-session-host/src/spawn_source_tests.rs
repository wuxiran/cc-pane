use super::SpawnSource;
use crate::SessionHost;
use anyhow::Result;
use cc_pty::{PtyProcess, PtySpawnResult};
use std::process::ExitStatus;
use std::sync::Arc;

struct FakeProcess;

impl PtyProcess for FakeProcess {
    fn resize(&self, _: u16, _: u16) -> Result<()> {
        Ok(())
    }
    fn pid(&self) -> u32 {
        4242
    }
    fn kill(&self) -> Result<()> {
        Ok(())
    }
    fn wait(&self) -> Result<ExitStatus> {
        Err(anyhow::anyhow!("fake process never exits"))
    }
}

#[test]
fn prespawned_source_is_taken_over_unchanged() {
    let process: Arc<dyn PtyProcess> = Arc::new(FakeProcess);
    let host = SessionHost::new();
    let spawned = host
        .spawn_process(SpawnSource::Prespawned(PtySpawnResult {
            process: Arc::clone(&process),
            reader: Box::new(std::io::empty()),
            writer: Box::new(std::io::sink()),
            policy_outcome: None,
        }))
        .expect("prespawned source never fails");
    assert!(Arc::ptr_eq(&spawned.process, &process));
    assert_eq!(spawned.process.pid(), 4242);
    assert!(spawned.policy_outcome.is_none());
}
