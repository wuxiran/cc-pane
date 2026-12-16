use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub(super) const FILE_BYTES: u64 = 8 * 1024 * 1024;
pub(super) const FILE_COUNT: usize = 8;
const RECORD_BYTES: usize = 64 * 1024;

pub(super) struct RingLog {
    directory: PathBuf,
    file: Option<File>,
    bytes: u64,
    limit: u64,
    count: usize,
}

impl RingLog {
    pub(super) fn new(directory: &Path, limit: u64, count: usize) -> io::Result<Self> {
        fs::create_dir_all(directory)?;
        let mut log = Self {
            directory: directory.into(),
            file: None,
            bytes: 0,
            limit,
            count,
        };
        log.open()?;
        Ok(log)
    }
    fn path(&self, index: usize) -> PathBuf {
        self.directory.join(if index == 0 {
            "performance.jsonl".into()
        } else {
            format!("performance.{index}.jsonl")
        })
    }
    fn open(&mut self) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(self.path(0))?;
        self.bytes = file.metadata()?.len();
        if self.bytes > 0 && self.bytes < self.limit {
            file.seek(SeekFrom::End(-1))?;
            let mut last = [0];
            file.read_exact(&mut last)?;
            if last[0] != b'\n' {
                file.write_all(b"\n")?;
                self.bytes += 1;
            }
        }
        self.file = Some(file);
        Ok(())
    }
    fn rotate(&mut self) -> io::Result<()> {
        self.file.take(); // Windows requires the writer closed before renaming.
        let oldest = self.path(self.count - 1);
        if oldest.exists() {
            fs::remove_file(oldest)?;
        }
        for index in (0..self.count - 1).rev() {
            let source = self.path(index);
            if source.exists() {
                fs::rename(source, self.path(index + 1))?;
            }
        }
        self.open()
    }
    pub(super) fn append(&mut self, value: &serde_json::Value) -> io::Result<()> {
        let mut data = serde_json::to_vec(value)?;
        data.push(b'\n');
        if data.len() > RECORD_BYTES || data.len() as u64 > self.limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "diagnostic record exceeds limit",
            ));
        }
        if self.file.is_none() {
            self.open()?;
        }
        if self.bytes + data.len() as u64 > self.limit {
            self.rotate()?;
        }
        if let Err(error) = self.file.as_mut().expect("writer opened").write_all(&data) {
            self.bytes = self.file.as_ref().expect("writer opened").metadata()?.len();
            return Err(error);
        }
        self.file.as_mut().expect("writer opened").flush()?;
        self.bytes += data.len() as u64;
        Ok(())
    }
}

#[cfg(test)]
#[path = "ring_log_tests.rs"]
mod tests;
