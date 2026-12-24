use super::{ccpanes_dir, project_cache_dir};
use std::{fs, io, path::Path};

pub(crate) fn check_cache_dirs(project: &Path) -> io::Result<()> {
    check_dir(&ccpanes_dir(project))?;
    check_dir(&project_cache_dir(project))
}

pub(super) fn check_dir(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if is_link(path, &meta) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Refusing to follow linked cache directory: {}",
                path.display()
            ),
        )),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

pub(super) fn is_link(_path: &Path, meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions also redirect directories. Cloud placeholders need not do so.
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
                && fs::read_link(_path).is_ok())
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}
