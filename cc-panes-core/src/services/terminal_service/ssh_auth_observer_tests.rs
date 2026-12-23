use super::*;

fn runtime(password: &str) -> Arc<Mutex<SshAuthRuntime>> {
    Arc::new(Mutex::new(SshAuthRuntime {
        prompt_buffer: String::new(),
        saved_password: password.to_string(),
        auto_response_sent: false,
    }))
}

/// 假写线程：记录写入并立即回执成功。
fn fake_writer() -> (
    mpsc::SyncSender<WriterCommand>,
    std::thread::JoinHandle<Vec<Vec<u8>>>,
) {
    let (tx, rx) = mpsc::sync_channel::<WriterCommand>(4);
    let handle = std::thread::spawn(move || {
        let mut writes = Vec::new();
        while let Ok(WriterCommand::Write { data, ack }) = rx.recv() {
            writes.push(data);
            let _ = ack.send(Ok(()));
        }
        writes
    });
    (tx, handle)
}

#[test]
fn replies_once_after_send_when_password_prompt_appears() {
    let runtime = runtime("hunter2");
    let (tx, writer) = fake_writer();
    let mut observer = SshAuthObserver::new(runtime.clone(), tx);
    let watch = ReaderIoWatch::new();
    let ctx = ObserverCtx::new("s1", &watch);

    observer.on_chunk(&ctx, "user@host's pass");
    observer.after_send(&ctx);
    assert!(!runtime.lock().unwrap().auto_response_sent);

    observer.on_chunk(&ctx, "word: ");
    // 应答只在 after_send 发生（输出先交给合批线程）。
    assert!(!runtime.lock().unwrap().auto_response_sent);
    observer.after_send(&ctx);
    assert!(runtime.lock().unwrap().auto_response_sent);
    assert!(runtime.lock().unwrap().prompt_buffer.is_empty());

    // 已应答过：再次出现提示不重复发送。
    observer.on_chunk(&ctx, "\r\nPassword: ");
    observer.after_send(&ctx);

    drop(observer);
    assert_eq!(writer.join().unwrap(), vec![b"hunter2\r".to_vec()]);
}

#[test]
fn prompt_buffer_trim_respects_char_boundaries() {
    let runtime = runtime("pw");
    let (tx, writer) = fake_writer();
    let mut observer = SshAuthObserver::new(runtime.clone(), tx);
    let watch = ReaderIoWatch::new();
    let ctx = ObserverCtx::new("s1", &watch);

    observer.on_chunk(&ctx, &"中".repeat(300));
    observer.after_send(&ctx);
    let len = runtime.lock().unwrap().prompt_buffer.len();
    assert!(len <= 512, "len={len}");

    drop(observer);
    assert!(writer.join().unwrap().is_empty());
}
