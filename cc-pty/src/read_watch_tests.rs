use super::*;
#[test]
fn natural_reader_exit_releases_lifetime_state() {
    let watch = Arc::new(ReaderIoWatch::new());
    {
        let _scope = watch.reader_scope();
        watch.mark_attempt();
        assert!(watch.lifecycle().unwrap().0);
    }
    assert!(!watch.lifecycle().unwrap().0);
    assert_eq!(watch.blocked_ms(), None);
    assert_eq!(Arc::strong_count(&watch), 1);
}
#[test]
fn panic_is_observable_without_retaining_a_reader_or_process() {
    let watch = Arc::new(ReaderIoWatch::new());
    let _ = std::panic::catch_unwind({
        let watch = watch.clone();
        move || {
            let _scope = watch.reader_scope();
            panic!("test reader failure");
        }
    });
    let (alive, panicked, _, _) = watch.lifecycle().unwrap();
    assert!(!alive && panicked);
    assert_eq!(Arc::strong_count(&watch), 1);
}
#[test]
fn completed_read_clears_wait_and_records_output_progress() {
    let watch = ReaderIoWatch::new();
    watch.mark_attempt();
    assert!(watch.blocked_ms().is_some());
    watch.mark_returned(true);
    assert_eq!(watch.blocked_ms(), None);
    assert!(watch.last_ok_ms_ago().is_some());
}
