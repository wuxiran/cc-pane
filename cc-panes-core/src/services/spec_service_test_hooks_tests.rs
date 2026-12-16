use std::cell::RefCell;

type Hook = Box<dyn FnOnce() -> Result<(), String>>;

thread_local! {
    static AFTER_ARCHIVE_RENAME: RefCell<Option<Hook>> = RefCell::new(None);
}

pub fn set_after_archive_rename(hook: impl FnOnce() -> Result<(), String> + 'static) {
    AFTER_ARCHIVE_RENAME.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
}

pub(super) fn after_archive_rename() -> Result<(), String> {
    match AFTER_ARCHIVE_RENAME.with(|slot| slot.borrow_mut().take()) {
        Some(hook) => hook(),
        None => Ok(()),
    }
}
