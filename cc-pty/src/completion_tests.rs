use super::*;
#[test]
fn natural_exit_drains_conpty_tail_and_preserves_exit_code() {
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = (|| -> Result<()> {
            let spawned = spawn_pty(PtyConfig {
                cols: 120,
                rows: 30,
                cwd: std::env::temp_dir(),
                command: std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into()),
                args: vec![
                    "/D".into(),
                    "/Q".into(),
                    "/C".into(),
                    "(for /L %i in (1,1,2000) do @echo TAIL-%i) & exit /B 7".into(),
                ],
                env: HashMap::new(),
                env_remove: vec![],
                resource_policy: SessionResourcePolicy::default(),
                on_job_memory_notify: None,
            })?;
            let mut reader = spawned.reader;
            let reading = std::thread::spawn(move || {
                let mut bytes = Vec::new();
                reader.read_to_end(&mut bytes).map(|_| bytes)
            });
            let exit = spawned.process.wait()?;
            spawned.process.close_output();
            let bytes = reading.join().map_err(|_| anyhow!("reader panicked"))??;
            assert_eq!(exit.code(), Some(7));
            let output = String::from_utf8_lossy(&bytes);
            assert!(output.contains("TAIL-1"));
            assert!(output.contains("TAIL-2000"));
            Ok(())
        })();
        let _ = done_tx.send(result);
    });
    done_rx
        .recv_timeout(std::time::Duration::from_secs(15))
        .expect("ConPTY must reach EOF after natural exit")
        .unwrap();
}
