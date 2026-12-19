//! Tokens reported for model calls issued by this editor under the local user profile.
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use fs4::fs_std::FileExt;
use serde::{Deserialize, Serialize};

use crate::SettingsStore;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    /// Includes cached input.
    pub input: u64,
    pub cached_input: u64,
    pub output: u64,
}

fn path() -> PathBuf {
    SettingsStore::at_default_location().path().with_file_name("chatgpt-usage.json")
}

pub fn totals() -> io::Result<TokenUsage> {
    read(&path())
}

pub fn record(usage: TokenUsage) -> io::Result<()> {
    record_at(&path(), usage)
}

fn read(path: &Path) -> io::Result<TokenUsage> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(TokenUsage::default()),
        Err(e) => return Err(e),
    };
    serde_json::from_reader(file).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn record_at(path: &Path, usage: TokenUsage) -> io::Result<()> {
    if usage.cached_input > usage.input {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Cached input exceeds total input."));
    }
    let parent = path.parent().ok_or_else(|| io::Error::other("Missing usage data directory."))?;
    fs::create_dir_all(parent)?;
    // The separate lock remains valid while the totals file is atomically replaced.
    let lock = File::options().read(true).write(true).create(true).truncate(false).open(path.with_extension("lock"))?;
    FileExt::lock_exclusive(&lock)?;
    let previous = read(path)?;
    let add = |a: u64, b: u64| a.checked_add(b).ok_or_else(|| io::Error::other("Token count exceeds supported range."));
    let updated = TokenUsage {
        input: add(previous.input, usage.input)?,
        cached_input: add(previous.cached_input, usage.cached_input)?,
        output: add(previous.output, usage.output)?,
    };
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(temp.as_file_mut(), &updated).map_err(io::Error::other)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_calls_add_each_report_once_and_cached_is_part_of_input() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("usage.json");
        assert_eq!(read(&path).unwrap(), TokenUsage::default());
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| record_at(&path, TokenUsage { input: 32, cached_input: 16, output: 5 }).unwrap());
            }
        });
        assert_eq!(read(&path).unwrap(), TokenUsage { input: 256, cached_input: 128, output: 40 });
    }

    #[test]
    fn a_damaged_counter_is_preserved_on_write_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("usage.json");
        fs::write(&path, b"incomplete").unwrap();
        assert!(record_at(&path, TokenUsage { input: 20, cached_input: 5, output: 4 }).is_err());
        assert_eq!(fs::read(path).unwrap(), b"incomplete");
    }
}
